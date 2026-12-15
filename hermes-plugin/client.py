"""Persistent supervised JSON-RPC 2.0 MCP client for DonSeTch.

Spawns ``donsetch mcp --supervised`` lazily on first tool call, keeps one warm
process alive across tool invocations (preserving HTTP/2 pools, caches, and
Tier-2 browser lanes), auto-recovers on crash/pipe errors, and discovers tool
schemas dynamically via ``tools/list`` so plugin maintenance stays near zero.
"""

from __future__ import annotations

from collections import deque
import json
import logging
import subprocess
import threading
import time
from pathlib import Path
from typing import Any, Callable, Optional

from . import binary as bin_helper

logger = logging.getLogger("donsetch.client")

MCP_PROTOCOL_VERSION = "2024-11-05"
INIT_TIMEOUT_S = 30.0
SHUTDOWN_GRACE_S = 2.0
CALL_DEADLINE_SLACK_S = 20.0
MAX_CALL_TIMEOUT_S = 620.0

# Mapping between MCP tool names exposed by the donsetch binary and the
# Hermes-facing native tool names (avoids colliding with Hermes's built-in
# `web_search` and `web_extract` tools).
MCP_TO_HERMES: dict[str, str] = {
    "web_search": "donsetch_search",
    "web_fetch": "donsetch_fetch",
    "web_crawl": "donsetch_crawl",
    "web_screenshot": "donsetch_screenshot",
}
HERMES_TO_MCP: dict[str, str] = {v: k for k, v in MCP_TO_HERMES.items()}

TOOL_EMOJIS: dict[str, str] = {
    "donsetch_search": "🔎",
    "donsetch_fetch": "🌐",
    "donsetch_crawl": "🕷️",
    "donsetch_screenshot": "📷",
}

# Fallback schemas used only before the binary has been queried once (for
# example on a fresh install before auto-download, or inside `hermes plugins
# validate`). Replaced automatically with live `tools/list` schemas as soon
# as the binary is present.
FALLBACK_SCHEMAS: dict[str, dict[str, Any]] = {
    "donsetch_search": {
        "name": "donsetch_search",
        "description": (
            "Keyless multi-source web search via DonSeTch. Supports operators "
            "(site:, filetype:, intitle:, -term, \"phrase\"), query_variants, "
            "freshness, intent, explicit BCP-47 lang, and top-result reading."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Search query string."},
                "max_results": {"type": "integer", "description": "Maximum results to return (default 5)."},
                "query_variants": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Optional additional search query variants.",
                },
                "intent": {"type": "string", "description": "Optional query intent (auto, web, code, paper, news, entity, image)."},
                "lang": {"type": "string", "description": "Optional explicit BCP-47 language/region tag (e.g. en, de-DE)."},
                "read": {"type": "integer", "description": "Hydrate snippets from the top N results."},
                "deadline_ms": {"type": "integer", "description": "Optional search deadline in milliseconds."},
            },
            "required": ["query"],
        },
    },
    "donsetch_fetch": {
        "name": "donsetch_fetch",
        "description": (
            "Read one or more web pages or PDFs as clean structured Markdown via DonSeTch "
            "(browserless Tier 1 + owned Tier-2 render fallback). Supports selective reading "
            "views: focus, must_contain, toc, section, offset, max_chars, since_last."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "url": {
                    "oneOf": [
                        {"type": "string"},
                        {"type": "array", "items": {"type": "string"}},
                    ],
                    "description": "Target URL (or array of URLs) or search handle to fetch.",
                },
                "focus": {"type": "string", "description": "Extract passages most relevant to this topic/question."},
                "must_contain": {"type": "string", "description": "Return passages containing this required term/phrase."},
                "section": {"type": "string", "description": "Read a specific section handle (from toc view)."},
                "toc": {"type": "boolean", "description": "Return a table of contents with section handles."},
                "max_chars": {"type": "integer", "description": "Maximum character budget for returned content."},
                "offset": {"type": "integer", "description": "Character offset for paging through long documents."},
                "since_last": {"type": "boolean", "description": "Show only changes since the previous fetch of this URL."},
                "deadline_ms": {"type": "integer", "description": "Optional fetch deadline in milliseconds."},
            },
            "required": ["url"],
        },
    },
    "donsetch_crawl": {
        "name": "donsetch_crawl",
        "description": (
            "Site-model web crawler (DonTread): map a site structure, plan a budgeted crawl "
            "with focus topics, run durable crawls returning compact cards with pN handles, "
            "expand handles via get, or diff changes."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "Seed URL to crawl or map."},
                "mode": {"type": "string", "description": "Crawl mode: full, map, plan, run, get, diff, sites, forget."},
                "focus": {"type": "string", "description": "Topic terms to prioritize during planning and digesting."},
                "max_pages": {"type": "integer", "description": "Maximum number of pages to fetch (default 10, max 200)."},
                "handle": {"type": "string", "description": "Page handle (e.g. p1) for mode='get'."},
                "job": {"type": "string", "description": "Durable job ID for mode='get'."},
                "resume": {"type": "string", "description": "Durable job ID to resume a previous crawl."},
                "deadline_s": {"type": "integer", "description": "Overall crawl deadline in seconds."},
            },
        },
    },
    "donsetch_screenshot": {
        "name": "donsetch_screenshot",
        "description": (
            "Capture a PNG screenshot of a web page via an isolated Chromium browser. "
            "Returns the captured image directly for visual inspection."
        ),
        "parameters": {
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "Target URL to screenshot."},
                "full_page": {"type": "boolean", "description": "Capture the full scrollable page."},
                "wait_ms": {"type": "integer", "description": "Extra wait after load in milliseconds."},
                "deadline_ms": {"type": "integer", "description": "Optional screenshot deadline in milliseconds."},
            },
            "required": ["url"],
        },
    },
}


def _positive_num(value: Any) -> Optional[float]:
    if isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        return float(value) if value > 0 else None
    if isinstance(value, str):
        try:
            parsed = float(value)
            return parsed if parsed > 0 else None
        except ValueError:
            return None
    return None


def call_timeout_for(mcp_tool: str, args: dict[str, Any], default_timeout_s: float) -> float:
    """Derive a client timeout that outlives the tool's own requested deadline."""
    budget_s: Optional[float] = None
    if mcp_tool == "web_crawl":
        secs = _positive_num(args.get("deadline_s"))
        budget_s = secs if secs is not None else 120.0
    else:
        ms = _positive_num(args.get("deadline_ms"))
        if ms is not None:
            budget_s = ms / 1000.0
    if budget_s is None:
        return max(10.0, min(default_timeout_s, MAX_CALL_TIMEOUT_S))
    return min(budget_s + CALL_DEADLINE_SLACK_S, MAX_CALL_TIMEOUT_S)


def mcp_tool_to_hermes_schema(mcp_tool_def: dict[str, Any]) -> Optional[tuple[str, dict[str, Any]]]:
    """Convert one MCP `tools/list` item into a Hermes tool `(hermes_name, schema)` pair."""
    mcp_name = str(mcp_tool_def.get("name") or "")
    hermes_name = MCP_TO_HERMES.get(mcp_name)
    if not hermes_name:
        return None
    input_schema = mcp_tool_def.get("inputSchema")
    if not isinstance(input_schema, dict):
        input_schema = {"type": "object", "properties": {}}
    schema: dict[str, Any] = {
        "name": hermes_name,
        "description": str(mcp_tool_def.get("description") or FALLBACK_SCHEMAS[hermes_name]["description"]),
        "parameters": input_schema,
    }
    return hermes_name, schema


def _format_mcp_result(result: dict[str, Any], *, allow_multimodal: bool = False) -> str | dict[str, Any]:
    """Convert an MCP `tools/call` result into a Hermes tool return value."""
    content = result.get("content")
    text_parts: list[str] = []
    image_parts: list[dict[str, Any]] = []

    if isinstance(content, list):
        for block in content:
            if not isinstance(block, dict):
                continue
            btype = block.get("type")
            if btype == "text" and isinstance(block.get("text"), str):
                text_parts.append(block["text"])
            elif btype == "image" and isinstance(block.get("data"), str):
                mime = str(block.get("mimeType") or "image/png")
                image_parts.append({
                    "type": "image_url",
                    "image_url": {"url": f"data:{mime};base64,{block['data']}"},
                })

    text_body = "\n".join(text_parts).strip()
    if not text_body and result.get("structuredContent") is not None:
        text_body = json.dumps(result["structuredContent"], ensure_ascii=False)
    if not text_body:
        text_body = json.dumps(result, ensure_ascii=False)

    if allow_multimodal and image_parts:
        mm_content: list[dict[str, Any]] = []
        if text_body:
            mm_content.append({"type": "text", "text": text_body})
        mm_content.extend(image_parts)
        return {
            "_multimodal": True,
            "content": mm_content,
            "text_summary": text_body or "Screenshot captured.",
        }

    return text_body


class _PendingRequest:
    __slots__ = ("event", "result", "error")

    def __init__(self) -> None:
        self.event = threading.Event()
        self.result: Any = None
        self.error: Optional[Exception] = None


class DonSeTchClient:
    """Thread-safe persistent JSON-RPC 2.0 client over `donsetch mcp --supervised`."""

    def __init__(
        self,
        data_dir: Path,
        *,
        get_config: Callable[[str, Any], Any],
        plugin_version: str = "",
        state: Any = None,
    ) -> None:
        self._data_dir = data_dir
        self._get_config = get_config
        self._plugin_version = (plugin_version or "").strip().lstrip("v")
        self._state = state
        self._lifecycle_lock = threading.RLock()
        self._write_lock = threading.Lock()
        self._pending_lock = threading.Lock()
        self._sync_lock = threading.Lock()
        self._sync_attempted_version: Optional[str] = None
        self._pending: dict[int, _PendingRequest] = {}
        self._next_id = 1
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self._reader: Optional[threading.Thread] = None
        self._stderr_reader: Optional[threading.Thread] = None
        self._initialized = False
        self._binary_path: Optional[Path] = None
        self._stderr_tail: deque[str] = deque(maxlen=20)

    def plugin_version(self) -> str:
        return self._plugin_version

    def configured_binary_path(self) -> str:
        val = self._get_config("binary_path", "")
        return str(val).strip() if val else ""

    def auto_install_enabled(self) -> bool:
        val = self._get_config("auto_install", True)
        return bool(val) if val is not None else True

    def sync_with_plugin_enabled(self) -> bool:
        val = self._get_config("sync_with_plugin", True)
        return bool(val) if val is not None else True

    def auto_update_enabled(self) -> bool:
        val = self._get_config("auto_update", False)
        return bool(val) if val is not None else False

    def default_timeout_s(self) -> float:
        raw = _positive_num(self._get_config("request_timeout_s", 120))
        return raw if raw is not None else 120.0

    def find_binary(self) -> Optional[Path]:
        return bin_helper.find_binary(self._data_dir, self.configured_binary_path())

    def ensure_binary(self) -> Path:
        return bin_helper.ensure_binary(
            self._data_dir,
            configured_path=self.configured_binary_path(),
            auto_install=self.auto_install_enabled(),
            target_version=self._plugin_version,
            sync_with_plugin=self.sync_with_plugin_enabled(),
        )

    def _record_synced_state(self, binary_path: Path) -> None:
        if self._state is None or not self._plugin_version:
            return
        fp = bin_helper.binary_fingerprint(binary_path)
        if not fp:
            return
        try:
            self._state.set(
                "plugin_binary_sync",
                {"plugin_version": self._plugin_version, "fingerprint": fp},
            )
        except Exception:
            pass

    def needs_plugin_sync(self) -> bool:
        """Fast check: True only when a plugin-managed binary exists and lags ``plugin_version``.

        Steady-state calls hit the cached ``(plugin_version, binary_fingerprint)`` stamp in
        plugin state and return False in sub-millisecond time with zero subprocesses or network I/O.
        """
        if not self.sync_with_plugin_enabled() or not bin_helper.parse_semver(self._plugin_version):
            return False
        if bin_helper.has_explicit_binary_override(self.configured_binary_path()):
            return False
        existing = self.find_binary()
        if existing is None or not bin_helper.is_managed_binary(existing, self._data_dir):
            return False
        fp = bin_helper.binary_fingerprint(existing)
        if fp and self._state is not None:
            try:
                cached = self._state.get("plugin_binary_sync")
                if (
                    isinstance(cached, dict)
                    and cached.get("plugin_version") == self._plugin_version
                    and cached.get("fingerprint") == fp
                ):
                    return False
            except Exception:
                pass
        installed = bin_helper.read_version(existing)
        if installed and not bin_helper.version_lt(installed, self._plugin_version):
            self._record_synced_state(existing)
            return False
        return True

    def sync_to_plugin_if_needed(
        self,
        *,
        force: bool = False,
        refresh_schemas: bool = False,
    ) -> Optional[dict[str, Any]]:
        """Sync the plugin-managed binary to ``plugin_version`` when bounded updates are active."""
        if not self.sync_with_plugin_enabled() or not bin_helper.parse_semver(self._plugin_version):
            return None
        with self._sync_lock:
            if not force and self._sync_attempted_version == self._plugin_version:
                return None
            if not force and not self.needs_plugin_sync():
                return None
            self._sync_attempted_version = self._plugin_version
            res = bin_helper.sync_binary_to_plugin(
                self._data_dir,
                self._plugin_version,
                configured_path=self.configured_binary_path(),
                auto_install=False,
                before_replace=self.close,
            )
            if res.get("status") in ("up_to_date", "synced", "ahead"):
                managed = bin_helper.managed_binary_path(self._data_dir)
                if managed.is_file():
                    self._record_synced_state(managed)
            if res.get("updated") and refresh_schemas:
                load_or_discover_schemas(self, self._state, force_refresh=True)
            return res

    @property
    def is_running(self) -> bool:
        with self._lifecycle_lock:
            return self._proc is not None and self._proc.poll() is None and self._initialized

    @property
    def active_binary(self) -> Optional[Path]:
        with self._lifecycle_lock:
            return self._binary_path or self.find_binary()

    def _fail_all_pending(self, exc: Exception) -> None:
        with self._pending_lock:
            items = list(self._pending.values())
            self._pending.clear()
        for req in items:
            req.error = exc
            req.event.set()

    def _stdout_loop(self, proc: subprocess.Popen[bytes]) -> None:
        stdout = proc.stdout
        if stdout is None:
            return
        try:
            for raw_line in stdout:
                line = raw_line.decode("utf-8", errors="replace").strip()
                if not line:
                    continue
                try:
                    msg = json.loads(line)
                except json.JSONDecodeError:
                    continue
                req_id = msg.get("id")
                if req_id is None:
                    continue
                with self._pending_lock:
                    req = self._pending.pop(req_id, None)
                if req is None:
                    continue
                if "error" in msg and msg["error"] is not None:
                    err_obj = msg["error"]
                    err_msg = err_obj.get("message", str(err_obj)) if isinstance(err_obj, dict) else str(err_obj)
                    req.error = RuntimeError(err_msg)
                else:
                    req.result = msg.get("result")
                req.event.set()
        except Exception as exc:
            logger.debug("DonSeTch stdout reader ended: %s", exc)
        finally:
            code = proc.poll()
            with self._lifecycle_lock:
                if self._proc is proc:
                    self._proc = None
                    self._initialized = False
            tail = " | ".join(list(self._stderr_tail)[-3:])
            detail = f" ({tail})" if tail else ""
            self._fail_all_pending(RuntimeError(f"donsetch MCP server exited (code {code}){detail}"))

    def _stderr_loop(self, proc: subprocess.Popen[bytes]) -> None:
        stderr = proc.stderr
        if stderr is None:
            return
        try:
            for raw_line in stderr:
                text = raw_line.decode("utf-8", errors="replace").strip()
                if text:
                    self._stderr_tail.append(text)
        except Exception:
            pass

    def _send_json(self, payload: dict[str, Any]) -> None:
        raw = (json.dumps(payload, separators=(",", ":")) + "\n").encode("utf-8")
        with self._write_lock:
            proc = self._proc
            if proc is None or proc.stdin is None or proc.poll() is not None:
                raise RuntimeError("donsetch MCP server is not running")
            proc.stdin.write(raw)
            proc.stdin.flush()

    def _rpc(self, method: str, params: dict[str, Any], timeout: float) -> Any:
        req = _PendingRequest()
        with self._pending_lock:
            req_id = self._next_id
            self._next_id += 1
            self._pending[req_id] = req
        try:
            self._send_json({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        except Exception as exc:
            with self._pending_lock:
                self._pending.pop(req_id, None)
            raise RuntimeError(f"Failed sending {method} to donsetch MCP server: {exc}") from exc

        if not req.event.wait(timeout=timeout):
            with self._pending_lock:
                self._pending.pop(req_id, None)
            # Notify the daemon so expensive in-flight crawls/fetches abort
            # instead of continuing in the background after client timeout.
            try:
                self._send_json(
                    {
                        "jsonrpc": "2.0",
                        "method": "notifications/cancelled",
                        "params": {"requestId": req_id, "reason": "client timeout"},
                    }
                )
            except Exception:
                pass
            raise TimeoutError(f"donsetch MCP {method} timed out after {timeout:.0f}s")
        if req.error is not None:
            raise req.error
        return req.result

    def start(self) -> None:
        """Ensure the supervised MCP server is running and initialized."""
        if self.is_running:
            return
        self.sync_to_plugin_if_needed(refresh_schemas=False)
        with self._lifecycle_lock:
            if self._proc is not None and self._proc.poll() is None and self._initialized:
                return
            self._stop_locked()
            binary_path = self.ensure_binary()
            self._stderr_tail.clear()

            kwargs: dict[str, Any] = {
                "stdin": subprocess.PIPE,
                "stdout": subprocess.PIPE,
                "stderr": subprocess.PIPE,
            }
            if bin_helper.is_windows() and hasattr(subprocess, "CREATE_NO_WINDOW"):
                kwargs["creationflags"] = subprocess.CREATE_NO_WINDOW

            proc = subprocess.Popen([str(binary_path), "mcp", "--supervised"], **kwargs)
            self._proc = proc
            self._binary_path = binary_path
            self._reader = threading.Thread(
                target=self._stdout_loop, args=(proc,), name="donsetch-mcp-stdout", daemon=True
            )
            self._stderr_reader = threading.Thread(
                target=self._stderr_loop, args=(proc,), name="donsetch-mcp-stderr", daemon=True
            )
            self._reader.start()
            self._stderr_reader.start()

            try:
                self._rpc(
                    "initialize",
                    {
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {},
                        "clientInfo": {
                            "name": "hermes-donsetch-plugin",
                            "version": self._plugin_version or "1.0.0",
                        },
                    },
                    timeout=INIT_TIMEOUT_S,
                )
                self._send_json({"jsonrpc": "2.0", "method": "notifications/initialized"})
                self._initialized = True
            except Exception:
                self._stop_locked()
                raise

    def list_tools(self) -> list[dict[str, Any]]:
        """Query the live tool schemas from the running binary."""
        self.start()
        result = self._rpc("tools/list", {}, timeout=INIT_TIMEOUT_S)
        tools = result.get("tools") if isinstance(result, dict) else None
        return tools if isinstance(tools, list) else []

    def call_tool_raw(self, mcp_tool: str, arguments: dict[str, Any]) -> dict[str, Any]:
        """Execute an MCP tool call and return the raw MCP result dict."""
        clean_args = {k: v for k, v in (arguments or {}).items() if v is not None}
        timeout = call_timeout_for(mcp_tool, clean_args, self.default_timeout_s())
        try:
            self.start()
            res = self._rpc("tools/call", {"name": mcp_tool, "arguments": clean_args}, timeout=timeout)
        except RuntimeError as exc:
            # One clean reconnect if the server died between calls.
            if "not running" in str(exc) or "exited" in str(exc) or "Broken pipe" in str(exc):
                self.close()
                self.start()
                res = self._rpc("tools/call", {"name": mcp_tool, "arguments": clean_args}, timeout=timeout)
            else:
                raise
        return res if isinstance(res, dict) else {"content": [{"type": "text", "text": str(res)}]}

    def call_tool(self, hermes_tool: str, arguments: dict[str, Any]) -> str | dict[str, Any]:
        """Call a DonSeTch tool by its Hermes tool name and format the result for Hermes."""
        mcp_name = HERMES_TO_MCP.get(hermes_tool, hermes_tool)
        raw = self.call_tool_raw(mcp_name, arguments)
        return _format_mcp_result(raw, allow_multimodal=True)

    def health_check(self) -> dict[str, Any]:
        """Run a live initialize + tools/list self-test and return latency + tool list."""
        t0 = time.monotonic()
        tools = self.list_tools()
        elapsed_ms = int((time.monotonic() - t0) * 1000)
        names = [str(t.get("name")) for t in tools if isinstance(t, dict) and t.get("name")]
        binary = self.active_binary
        version = bin_helper.read_version(binary) if binary else ""
        return {
            "ok": len(names) > 0,
            "elapsed_ms": elapsed_ms,
            "binary": str(binary) if binary else "",
            "version": version,
            "mcp_tools": names,
        }

    def _stop_locked(self) -> None:
        proc = self._proc
        self._proc = None
        self._initialized = False
        if proc is None:
            return
        try:
            if proc.stdin is not None:
                proc.stdin.close()
        except OSError:
            pass
        if proc.poll() is None:
            try:
                proc.terminate()
                proc.wait(timeout=SHUTDOWN_GRACE_S)
            except (OSError, subprocess.TimeoutExpired):
                try:
                    proc.kill()
                except OSError:
                    pass
        self._fail_all_pending(RuntimeError("donsetch MCP server stopped"))

    def close(self) -> None:
        with self._lifecycle_lock:
            self._stop_locked()


def load_or_discover_schemas(
    client: DonSeTchClient,
    state: Any,
    *,
    force_refresh: bool = False,
) -> dict[str, dict[str, Any]]:
    """Return Hermes tool schemas with zero startup overhead when cached.

    - Uses cached schemas from `state` when the installed binary fingerprint matches.
    - Discovers live schemas from `donsetch mcp` when a binary is installed and cache
      is missing or stale (zero maintenance when donsetch adds/changes parameters).
    - Falls back cleanly to `FALLBACK_SCHEMAS` when no binary is installed yet so
      Hermes startup and `hermes plugins validate` never block on network I/O.
    """
    schemas = {k: dict(v) for k, v in FALLBACK_SCHEMAS.items()}
    binary = client.find_binary()
    if binary is None:
        return schemas

    fp = bin_helper.binary_fingerprint(binary)
    if not force_refresh and fp and state is not None:
        try:
            cached = state.get("cached_schemas")
            if isinstance(cached, dict) and cached.get("fingerprint") == fp:
                stored = cached.get("schemas")
                if isinstance(stored, dict) and stored:
                    for name, spec in stored.items():
                        if name in schemas and isinstance(spec, dict):
                            schemas[name] = spec
                    return schemas
        except Exception:
            pass

    # Query live schemas only when explicitly refreshing or cache missed for a present binary.
    try:
        mcp_tools = client.list_tools()
        discovered: dict[str, dict[str, Any]] = {}
        for item in mcp_tools:
            if not isinstance(item, dict):
                continue
            converted = mcp_tool_to_hermes_schema(item)
            if converted is not None:
                h_name, h_schema = converted
                discovered[h_name] = h_schema
        if discovered:
            schemas.update(discovered)
            if fp and state is not None:
                try:
                    state.set("cached_schemas", {"fingerprint": fp, "schemas": discovered})
                except Exception:
                    pass
    except Exception as exc:
        logger.debug("Using fallback schemas (live discovery skipped: %s)", exc)
    return schemas
