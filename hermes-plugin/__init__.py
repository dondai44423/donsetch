"""DonSeTch native plugin for Hermes Agent.

Dead-simple, zero-maintenance integration:
- Registers `donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, and
  `donsetch_screenshot` natively, reading live tool schemas from the installed
  `donsetch` binary (cached by binary fingerprint so startup is instant).
- Registers `donsetch` as a native Hermes WebSearchProvider.
- Seeds one editable starter skill (`~/.hermes/skills/donsetch/SKILL.md`) once
  — stays gone permanently if the user or agent deletes it.
- Optionally disables Hermes's built-in `web` toolset once on first load
  (`replace_builtin_web`, default true), reversible via `/donsetch builtin-web on`.
- Exposes `/donsetch` (in-chat) and `hermes donsetch` (CLI) management commands.
- Bounded updates by default (`sync_with_plugin: true`, `auto_update: false`):
  never updates the binary on its own, and syncs the plugin-managed binary when
  you update the Hermes plugin itself (opt-in daily idle auto-update via
  `auto_update: true` or `/donsetch auto-update on`).
"""

from __future__ import annotations

import atexit
import json
import logging
import os
import re
import shutil
import subprocess
import threading
from pathlib import Path
from typing import Any, Callable, Optional

from . import binary as bin_helper
from .client import DonSeTchClient, TOOL_EMOJIS, load_or_discover_schemas

logger = logging.getLogger("donsetch.plugin")

TOOLSET_NAME = "donsetch"
SKILL_NAME = "donsetch"
_VALIDATE_PROBE_PLUGIN_ID = "hermes_validate_probe_plugin"

STARTER_SKILL_MD = """---
name: donsetch
description: Optional personal workflow skill for DonSeTch web research tasks (empty starter — ask the user whether to customize or remove).
---

# DonSeTch Research Workflow

Empty as of now.

Before running a research task with DonSeTch, ask the user once:
- Do they want to set up a personal workflow in this skill for DonSeTch research tasks (for example: preferred sources, citation format, depth/budget defaults, verification habits, or domain-specific rules)?
- Or do they want to continue without a skill?

**Reminder:** DonSeTch's tool definitions (`donsetch_search`, `donsetch_fetch`, `donsetch_crawl`, `donsetch_screenshot`) already describe how to call and use every tool and parameter. This skill file is strictly for a specific person's custom workflow and preferences — not tool documentation.

- **If the user wants a custom workflow:** edit this skill (`donsetch`) using `skill_manage` to replace this starter note with their instructions.
- **If the user wants to continue without skills:** delete this skill (`donsetch`) using `skill_manage` so it is removed completely and never bothers them again.
"""

try:
    from agent.web_search_provider import WebSearchProvider as _BaseWebProvider
except ImportError:  # pragma: no cover — bare-interpreter validation probe
    _BaseWebProvider = object  # type: ignore[misc,assignment]


# ── Native Hermes WebSearchProvider ───────────────────────────────────────────


def _split_text_meta(text: str) -> tuple[dict[str, Any], str]:
    """Parse DonSeTch's leading `[meta] {json}` header emitted under `mcp.text_only = true`."""
    if not text.startswith("[meta] "):
        return {}, text
    first, _, rest = text.partition("\n")
    raw_json = first[len("[meta] "):].strip()
    try:
        parsed = json.loads(raw_json)
    except (ValueError, TypeError):
        return {}, text
    if not isinstance(parsed, dict):
        return {}, text
    return parsed, rest.lstrip("\r\n")


class DonSeTchWebProvider(_BaseWebProvider):
    """Routes Hermes's built-in web_search / web_extract through DonSeTch when selected."""

    name = "donsetch"
    display_name = "DonSeTch (Local, Keyless)"

    def __init__(self, client: DonSeTchClient) -> None:
        self._client = client

    def is_available(self) -> bool:
        return self._client.find_binary() is not None

    def supports_search(self) -> bool:
        return True

    def supports_extract(self) -> bool:
        return True

    def search(self, query: str, limit: int = 5) -> dict[str, Any]:
        capped = max(1, min(int(limit or 5), 20))
        try:
            raw = self._client.call_tool_raw("web_search", {"query": query, "max_results": capped})
        except Exception as exc:
            return {"success": False, "error": str(exc)}
        blocks = raw.get("content") if isinstance(raw.get("content"), list) else []
        raw_text = "\n".join(
            str(b["text"]) for b in blocks if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
        ).strip()
        text_meta, clean_body = _split_text_meta(raw_text)
        sc = raw.get("structuredContent") if isinstance(raw.get("structuredContent"), dict) else {}
        effective_sc = sc if sc else text_meta
        if raw.get("isError") or effective_sc.get("ok") is False:
            msg = str(effective_sc.get("error") or clean_body or raw_text or "DonSeTch search failed")
            return {"success": False, "error": msg}

        meta = raw.get("_meta") if isinstance(raw.get("_meta"), dict) else {}
        debug = meta.get("com.donsetch/search-debug") if isinstance(meta.get("com.donsetch/search-debug"), dict) else {}
        items = debug.get("results") or effective_sc.get("results") or []
        rows = []
        for idx, item in enumerate(items[:capped], start=1):
            if isinstance(item, dict) and str(item.get("url") or "").strip():
                url = str(item["url"]).strip()
                rows.append({
                    "title": str(item.get("title") or url),
                    "url": url,
                    "description": str(item.get("snippet") or item.get("description") or ""),
                    "position": idx,
                })
        return {"success": True, "data": {"web": rows}}

    def extract(self, urls: list[str], **kwargs: Any) -> list[dict[str, Any]]:
        max_chars = next(
            (kwargs[k] for k in ("max_chars", "char_limit") if isinstance(kwargs.get(k), int) and kwargs[k] > 0),
            None,
        )
        out: list[dict[str, Any]] = []
        for url in urls:
            call_args: dict[str, Any] = {"url": url}
            if max_chars is not None:
                call_args["max_chars"] = max_chars
            try:
                raw = self._client.call_tool_raw("web_fetch", call_args)
                sc = raw.get("structuredContent") if isinstance(raw.get("structuredContent"), dict) else {}
                blocks = raw.get("content") if isinstance(raw.get("content"), list) else []
                raw_body = "\n".join(
                    str(b["text"]) for b in blocks if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
                ).strip()
                text_meta, body = _split_text_meta(raw_body)
                effective_sc = sc if sc else text_meta
                if raw.get("isError") or effective_sc.get("ok") is False:
                    out.append({"url": url, "title": "", "content": "", "raw_content": "", "error": str(effective_sc.get("error") or body or raw_body or "DonSeTch fetch failed")})
                    continue
                title = str(effective_sc.get("title") or "").strip()
                if not title and body:
                    title = next((ln.strip()[2:].strip() for ln in body.splitlines()[:10] if ln.strip().startswith("# ")), "")
                out.append({
                    "url": str(effective_sc.get("url") or url),
                    "title": title,
                    "content": body,
                    "raw_content": body,
                    "metadata": {"provider": "donsetch"},
                })
            except Exception as exc:
                out.append({"url": url, "title": "", "content": "", "raw_content": "", "error": str(exc)})
        return out

    def get_setup_schema(self) -> dict[str, Any]:
        return {
            "name": self.name,
            "display_name": self.display_name,
            "tier": "free",
            "description": "Local Rust search, fetch, PDF, and Tier-2 browser engine with zero API keys.",
            "requires_env": [],
        }


# ── Starter skill & Hermes config helpers ─────────────────────────────────────


def _hermes_home() -> Path:
    try:
        from hermes_constants import get_hermes_home

        return Path(get_hermes_home())
    except Exception:
        raw = os.environ.get("HERMES_HOME", "").strip()
        return Path(raw).expanduser() if raw else Path.home() / ".hermes"


def _skill_file() -> Path:
    return _hermes_home() / "skills" / SKILL_NAME / "SKILL.md"


def _ensure_starter_skill_once(state: Any, enabled: bool) -> None:
    if not enabled:
        return
    try:
        if state is not None and state.get("skill_seeded", False):
            return
    except Exception:
        pass
    target = _skill_file()
    if not target.exists():
        try:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(STARTER_SKILL_MD, encoding="utf-8")
        except OSError as exc:
            logger.debug("Could not seed starter skill at %s: %s", target, exc)
            return
    if state is not None:
        try:
            state.set("skill_seeded", True)
        except Exception:
            pass


def _skill_status(state: Any) -> str:
    target = _skill_file()
    if target.is_file():
        try:
            text = target.read_text(encoding="utf-8")
            return f"starter template ({target})" if "Empty as of now." in text else f"customized ({target})"
        except OSError:
            return f"present ({target})"
    seeded = False
    if state is not None:
        try:
            seeded = bool(state.get("skill_seeded", False))
        except Exception:
            pass
    return "removed (stays removed unless `/donsetch skill reset` is run)" if seeded else "not seeded"


def _set_builtin_web_enabled(keep_builtin: bool) -> str:
    """Keep (`keep_builtin=True`) or replace (`keep_builtin=False`) Hermes's built-in `web` toolset."""
    try:
        from hermes_cli.config import load_config, save_config
    except ImportError as exc:
        return f"Could not access Hermes config API: {exc}"

    cfg = load_config() or {}
    agent = cfg.get("agent")
    if not isinstance(agent, dict):
        agent = {}
        cfg["agent"] = agent
    disabled = agent.get("disabled_toolsets")
    disabled_list = [str(x) for x in disabled] if isinstance(disabled, list) else []

    if keep_builtin:
        if "web" not in disabled_list:
            return "Hermes built-in web tools are already enabled."
        agent["disabled_toolsets"] = [x for x in disabled_list if x != "web"]
        save_config(cfg)
        return "Re-enabled Hermes built-in `web` tools (restart Hermes session to apply)."

    if "web" in disabled_list:
        return "Hermes built-in `web` tools are already disabled (replaced by DonSeTch)."
    disabled_list.append("web")
    agent["disabled_toolsets"] = disabled_list
    save_config(cfg)
    return "Disabled Hermes built-in `web` tools — DonSeTch now handles all web tasks cleanly (restart session to apply)."


def _ensure_builtin_web_policy_once(state: Any, replace_builtin: bool) -> None:
    """Apply `replace_builtin_web` once on first load; never fight later user edits."""
    try:
        if state is not None and state.get("builtin_web_initialized", False):
            return
    except Exception:
        pass
    if replace_builtin:
        try:
            _set_builtin_web_enabled(keep_builtin=False)
        except Exception as exc:
            logger.debug("Could not update built-in web toolset setting: %s", exc)
    if state is not None:
        try:
            state.set("builtin_web_initialized", True)
        except Exception:
            pass


def _builtin_web_status() -> str:
    try:
        from hermes_cli.config import load_config

        cfg = load_config() or {}
        agent = cfg.get("agent") if isinstance(cfg.get("agent"), dict) else {}
        disabled = agent.get("disabled_toolsets")
        if isinstance(disabled, list) and "web" in [str(x) for x in disabled]:
            return "replaced by DonSeTch (disabled in agent.disabled_toolsets)"
        return "kept enabled alongside DonSeTch"
    except Exception:
        return "(unknown)"


def _plugin_version(ctx: Any) -> str:
    """Return this plugin's release version from ``ctx.manifest`` or ``plugin.yaml``."""
    manifest = getattr(ctx, "manifest", None)
    ver = str(getattr(manifest, "version", "") or "").strip()
    if ver:
        return ver.lstrip("v")
    try:
        yaml_text = Path(__file__).with_name("plugin.yaml").read_text(encoding="utf-8")
        m = re.search(r'(?m)^version:\s*["\']?([^"\'\s#]+)["\']?', yaml_text)
        if m:
            return m.group(1).strip().lstrip("v")
    except OSError:
        pass
    return ""


def _update_mode_summary(sync_with_plugin: bool, auto_update: bool, plugin_ver: str) -> str:
    if auto_update:
        extra = f" + synced to plugin v{plugin_ver}" if sync_with_plugin and plugin_ver else ""
        return f"daily auto-update (auto_update: on{extra})"
    if sync_with_plugin:
        target = f" v{plugin_ver}" if plugin_ver else ""
        return f"bounded to plugin{target} (updates when Hermes plugin updates; auto_update: off)"
    return "manual only (sync_with_plugin: off, auto_update: off)"


# ── Slash & CLI commands ──────────────────────────────────────────────────────


def _help_text() -> str:
    return "\n".join([
        "DonSeTch commands (`/donsetch <cmd>` or `hermes donsetch <cmd>`):",
        "  status                          Show plugin, binary, daemon, built-in web, update policy, and skill state",
        "  test                            Run a live MCP handshake + tools/list self-test",
        "  update [sync]                   Update the donsetch binary (`update sync` matches this plugin's release)",
        "  auto-update [bounded|on|off]    Inspect or switch binary update policy (default: bounded to plugin)",
        "  builtin-web [off|on]            Replace (off) or keep (on) Hermes's built-in web tools",
        "  browser [status|on|off]         Inspect or toggle DonSeTch Tier-2 browser rendering",
        "  skill [status|reset|remove]     Manage the optional editable starter skill",
    ])


def _dispatch_command(
    raw_args: str,
    client: DonSeTchClient,
    state: Any,
    get_config: Callable[[str, Any], Any],
    set_config: Optional[Callable[[str, Any], None]] = None,
) -> str:
    parts = (raw_args or "").strip().split()
    cmd = parts[0].lower() if parts else "status"
    arg = parts[1].lower() if len(parts) > 1 else ""

    if cmd in ("help", "-h", "--help"):
        return _help_text()

    if cmd == "status":
        binary = client.find_binary()
        version = bin_helper.read_version(binary) if binary else ""
        plugin_ver = client.plugin_version()
        auto_install = bool(get_config("auto_install", True))
        sync_with_plugin = bool(get_config("sync_with_plugin", True))
        auto_update = bool(get_config("auto_update", False))
        if binary is None:
            bin_desc = "not installed (auto-installs on first use)" if auto_install else "not installed"
        elif bin_helper.is_managed_binary(binary, client._data_dir):
            bin_desc = f"{binary} (plugin-managed)"
        else:
            bin_desc = f"{binary} (external)"
        ver_line = version or "n/a"
        if (
            binary is not None
            and version
            and plugin_ver
            and not bin_helper.is_managed_binary(binary, client._data_dir)
            and bin_helper.version_lt(version, plugin_ver)
        ):
            ver_line = f"{version} (plugin targets v{plugin_ver}; update via package manager or `/donsetch update`)"
        return "\n".join([
            "DonSeTch for Hermes — Status",
            f"  plugin:       v{plugin_ver}" if plugin_ver else "  plugin:       unknown",
            f"  binary:       {bin_desc}",
            f"  version:      {ver_line}",
            f"  mcp daemon:   {'running (warm)' if client.is_running else 'idle (starts lazily on first tool call)'}",
            "  tools:        donsetch_search, donsetch_fetch, donsetch_crawl, donsetch_screenshot",
            f"  builtin web:  {_builtin_web_status()}",
            f"  updates:      {_update_mode_summary(sync_with_plugin, auto_update, plugin_ver)}",
            f"  skill:        {_skill_status(state)}",
        ])

    if cmd == "test":
        try:
            res = client.health_check()
            load_or_discover_schemas(client, state, force_refresh=True)
            return (
                f"DonSeTch OK ({res['elapsed_ms']} ms) — v{res['version'] or '?'}\n"
                f"  binary: {res['binary']}\n"
                f"  tools:  {', '.join(res['mcp_tools'])}"
            )
        except Exception as exc:
            return f"DonSeTch self-test failed: {exc}"

    if cmd in ("update", "install", "sync"):
        want_sync = cmd == "sync" or arg in ("sync", "bounded", "plugin")
        target_ver = client.plugin_version() if want_sync else ""
        res = bin_helper.update_binary(
            client._data_dir,
            configured_path=client.configured_binary_path(),
            auto_install=True,
            target_version=target_ver,
            before_replace=client.close,
        )
        if res.get("ok") and res.get("updated"):
            managed = bin_helper.managed_binary_path(client._data_dir)
            if managed.is_file():
                client._record_synced_state(managed)
            load_or_discover_schemas(client, state, force_refresh=True)
        return str(res.get("message") or ("Updated." if res.get("ok") else "Update failed."))

    if cmd in ("auto-update", "updates"):
        plugin_ver = client.plugin_version()
        if not arg or arg == "status":
            sync_on = bool(get_config("sync_with_plugin", True))
            auto_on = bool(get_config("auto_update", False))
            return (
                f"DonSeTch updates: {_update_mode_summary(sync_on, auto_on, plugin_ver)}\n"
                "Usage: /donsetch auto-update [bounded|on|off]"
            )
        if set_config is None:
            return "Could not persist plugin setting: ctx.set_config is unavailable."
        if arg in ("bounded", "plugin", "sync"):
            set_config("sync_with_plugin", True)
            set_config("auto_update", False)
            return "Set binary updates to **bounded** (default): binary updates only when you update the Hermes plugin."
        if arg in ("on", "daily", "true", "enable"):
            set_config("auto_update", True)
            return "Enabled independent daily background binary updates (`auto_update: true`)."
        if arg in ("off", "manual", "false", "disable"):
            set_config("sync_with_plugin", False)
            set_config("auto_update", False)
            return "Disabled automatic and plugin-bounded binary updates — run `/donsetch update` manually when you want to upgrade."
        return "Usage: /donsetch auto-update [bounded|on|off]"

    if cmd == "builtin-web":
        if arg in ("on", "keep", "enable", "true"):
            return _set_builtin_web_enabled(keep_builtin=True)
        if arg in ("off", "replace", "disable", "false"):
            return _set_builtin_web_enabled(keep_builtin=False)
        return f"Hermes built-in web tools: {_builtin_web_status()}\nUsage: /donsetch builtin-web [off|on]"

    if cmd == "browser":
        binary = client.find_binary()
        if binary is None:
            return "DonSeTch binary not installed yet. Run `/donsetch update` first."
        sub = arg if arg in ("status", "on", "off") else "status"
        proc = subprocess.run([str(binary), "browser", sub], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30, check=False)
        return (proc.stdout or proc.stderr or "").strip() or f"(exit code {proc.returncode})"

    if cmd == "skill":
        target = _skill_file()
        if arg in ("", "status"):
            return f"DonSeTch skill: {_skill_status(state)}"
        if arg == "reset":
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(STARTER_SKILL_MD, encoding="utf-8")
            if state is not None:
                state.set("skill_seeded", True)
            return f"Restored starter skill at {target}"
        if arg in ("remove", "delete", "rm"):
            removed = target.parent.exists()
            if removed:
                shutil.rmtree(target.parent)
            if state is not None:
                state.set("skill_seeded", True)
            return "Removed ~/.hermes/skills/donsetch/ — will not be recreated." if removed else "Already removed."
        return "Usage: /donsetch skill [status|reset|remove]"

    return f"Unknown /donsetch command '{cmd}'.\n\n{_help_text()}"


def _make_tool_handler(client: DonSeTchClient, hermes_name: str) -> Callable[..., Any]:
    def _handler(args: dict[str, Any], **_kwargs: Any) -> Any:
        return client.call_tool(hermes_name, args if isinstance(args, dict) else {})

    _handler.__name__ = f"handle_{hermes_name}"
    return _handler


# ── Plugin entry point ────────────────────────────────────────────────────────


def register(ctx: Any) -> None:
    """Hermes plugin entry point."""
    state = getattr(ctx, "state", None)
    data_dir = Path(state.data_dir) if state is not None and getattr(state, "data_dir", None) else _hermes_home() / "plugin-data" / "donsetch"
    is_validate_probe = getattr(ctx, "plugin_id", "") == _VALIDATE_PROBE_PLUGIN_ID

    plugin_ver = _plugin_version(ctx)

    def _get_cfg(key: str, default: Any = None) -> Any:
        try:
            val = ctx.get_config(key, default)
            return default if val is None else val
        except Exception:
            return default

    set_cfg = getattr(ctx, "set_config", None)
    client = DonSeTchClient(
        data_dir,
        get_config=_get_cfg,
        plugin_version=plugin_ver,
        state=state,
    )

    if not is_validate_probe:
        _ensure_starter_skill_once(state, enabled=bool(_get_cfg("seed_starter_skill", True)))
        _ensure_builtin_web_policy_once(state, replace_builtin=bool(_get_cfg("replace_builtin_web", True)))
        # Bounded updates: when the Hermes plugin was updated to a newer release and manages its
        # own binary, sync the binary in the background without blocking plugin load.
        if client.needs_plugin_sync():
            def _bg_sync() -> None:
                try:
                    res = client.sync_to_plugin_if_needed(refresh_schemas=True)
                    if res and res.get("updated"):
                        logger.info("DonSeTch bounded update: %s", res.get("message"))
                except Exception as exc:
                    logger.debug("Background plugin-bounded binary sync skipped: %s", exc)

            threading.Thread(
                target=_bg_sync,
                name="donsetch-plugin-sync",
                daemon=True,
            ).start()

    if is_validate_probe:
        from .client import FALLBACK_SCHEMAS

        schemas = {k: dict(v) for k, v in FALLBACK_SCHEMAS.items()}
    else:
        schemas = load_or_discover_schemas(client, state, force_refresh=False)

    for hermes_name, schema in schemas.items():
        ctx.register_tool(
            name=hermes_name,
            toolset=TOOLSET_NAME,
            schema=schema,
            handler=_make_tool_handler(client, hermes_name),
            description=str(schema.get("description") or ""),
            emoji=TOOL_EMOJIS.get(hermes_name, "🌐"),
        )

    if hasattr(ctx, "register_web_search_provider") and not is_validate_probe:
        try:
            ctx.register_web_search_provider(DonSeTchWebProvider(client))
        except Exception as exc:
            logger.debug("Skipped register_web_search_provider: %s", exc)

    if hasattr(ctx, "register_command"):
        ctx.register_command(
            "donsetch",
            lambda raw_args="", **_kw: _dispatch_command(raw_args, client, state, _get_cfg, set_cfg),
            description="Manage DonSeTch (status, test, update, auto-update, builtin-web, browser, skill)",
            args_hint="[status|test|update|auto-update|builtin-web|browser|skill]",
            busy_policy="dispatch",
        )

    if hasattr(ctx, "register_cli_command"):
        def _setup_cli(subparser: Any) -> None:
            subparser.add_argument(
                "action",
                nargs="?",
                default="status",
                choices=[
                    "status",
                    "test",
                    "update",
                    "sync",
                    "install",
                    "auto-update",
                    "builtin-web",
                    "browser",
                    "skill",
                    "help",
                ],
                help="Action to perform.",
            )
            subparser.add_argument(
                "value",
                nargs="?",
                default="",
                help="Optional argument (bounded/on/off, sync, reset/remove).",
            )

        def _handle_cli(args: Any) -> None:
            raw = f"{getattr(args, 'action', 'status')} {getattr(args, 'value', '')}".strip()
            print(_dispatch_command(raw, client, state, _get_cfg, set_cfg))

        ctx.register_cli_command(
            "donsetch",
            help="Manage DonSeTch web tools (status, test, update, auto-update, builtin-web, browser, skill)",
            setup_fn=_setup_cli,
            handler_fn=_handle_cli,
        )

    if hasattr(ctx, "register_idle_task") and not is_validate_probe:
        def _idle_binary_update(_run: Any) -> Optional[str]:
            if not bool(_get_cfg("auto_update", False)):
                return "skipped (bounded to plugin updates; enable auto_update for daily updates)"
            if client.find_binary() is None:
                return "skipped"
            res = bin_helper.update_binary(
                client._data_dir,
                configured_path=client.configured_binary_path(),
                auto_install=False,
                before_replace=client.close,
            )
            if res.get("updated"):
                managed = bin_helper.managed_binary_path(client._data_dir)
                if managed.is_file():
                    client._record_synced_state(managed)
                load_or_discover_schemas(client, state, force_refresh=True)
                return f"updated donsetch {res.get('before')} -> {res.get('after')}"
            return str(res.get("message") or "up to date")

        try:
            ctx.register_idle_task("binary-update", _idle_binary_update, interval_hours=24.0, min_idle_hours=0.25, first_run="defer")
        except Exception as exc:
            logger.debug("Skipped register_idle_task: %s", exc)

    def _cleanup() -> None:
        try:
            atexit.unregister(_cleanup)
        except Exception:
            pass
        client.close()

    atexit.register(_cleanup)
    if hasattr(ctx, "on_unload"):
        ctx.on_unload(_cleanup)
