#!/usr/bin/env node
'use strict';

// Binary resolution for the npm package, shared by every consumer:
// bin/donsetch.js (the CLI / MCP wrapper), install.js (failure-path
// acknowledgement), and pi-extension.ts.
//
// Order:
//   1. DONSETCH_BINARY            explicit override, wins over everything
//   2. <pkg>/binaries/<name>      the pinned copy (upgraded if stamp < package.json)
//   3. versioned user cache       read-only global packages need no sudo
//   4. install.js                 fetch the pinned copy on first use / upgrade
//   5. an existing binary         stale local copy or PATH, $CARGO_HOME/bin, ~/.cargo/bin
//   6. hard failure               curated, names every way out
//
// The installer runs IN THIS PROCESS (`install()` from install.js),
// never as `process.execPath install.js`: under a compiled host —
// Pi-Bolt is a Bun-compiled pi — process.execPath is that host, not a
// JS runtime, and it rejects install.js's arguments as its own
// (issue #450). A host that can run this file can run install.js.

const fs = require('fs');
const path = require('path');
const os = require('os');
const crypto = require('crypto');

const BINARY_NAME = process.platform === 'win32' ? 'donsetch.exe' : 'donsetch';

function isExecutableFile(p) {
  try {
    if (!fs.statSync(p).isFile()) return false;
    if (process.platform !== 'win32') fs.accessSync(p, fs.constants.X_OK);
    return true;
  } catch (_) {
    return false;
  }
}

function real(p) {
  try {
    return fs.realpathSync(p);
  } catch (_) {
    return p;
  }
}

function packageBinary(pkgDir) {
  return path.join(pkgDir, 'binaries', BINARY_NAME);
}

// A system-wide npm package can be read-only to its caller. First-run
// installation still works without sudo, in a versioned per-user cache.
function cachedBinary(pkgDir) {
  const version = require(path.join(pkgDir, 'package.json')).version;
  const home = os.homedir();
  let root = process.env.DONSETCH_CACHE_DIR;
  if (root && !path.isAbsolute(root)) throw new Error('DONSETCH_CACHE_DIR must be absolute');
  if (root) console.error('donsetch: using DONSETCH_CACHE_DIR with package digest verification');
  if (!root) {
    const base = process.platform === 'win32'
      ? (process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local'))
      : process.platform === 'darwin'
        ? path.join(home, 'Library', 'Caches')
        : (process.env.XDG_CACHE_HOME || path.join(home, '.cache'));
    root = path.join(base, 'donsetch');
  }
  return path.join(root, 'npm', version, `${process.platform}-${process.arch}`, BINARY_NAME);
}

// Parse basic semver `major.minor.patch[-prerelease]`.
function parseSemver(ver) {
  const m = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/.exec(String(ver || '').trim());
  if (!m) return null;
  return {
    major: Number(m[1]),
    minor: Number(m[2]),
    patch: Number(m[3]),
    pre: m[4] || null,
  };
}

function compareSemver(a, b) {
  const va = parseSemver(a);
  const vb = parseSemver(b);
  if (!va || !vb) return 0;
  if (va.major !== vb.major) return va.major < vb.major ? -1 : 1;
  if (va.minor !== vb.minor) return va.minor < vb.minor ? -1 : 1;
  if (va.patch !== vb.patch) return va.patch < vb.patch ? -1 : 1;
  if (va.pre && !vb.pre) return -1;
  if (!va.pre && vb.pre) return 1;
  if (va.pre && vb.pre && va.pre !== vb.pre) return va.pre < vb.pre ? -1 : 1;
  return 0;
}

// True when `<binaryPath>.version` exists and records a version strictly
// older than `pinned`. Unstamped binaries (dev builds, fixtures) and
// newer binaries (`donsetch update`) are kept as-is.
function needsStampedUpgrade(binaryPath, pinned) {
  if (!pinned || process.env.DONSETCH_SKIP_DOWNLOAD === '1') return false;
  const stampPath = `${binaryPath}.version`;
  if (!fs.existsSync(stampPath)) return false;
  try {
    const stamp = fs.readFileSync(stampPath, 'utf8').trim();
    if (!stamp) return false;
    return compareSemver(stamp, pinned) < 0;
  } catch (_) {
    return false;
  }
}

// The package-local copy, with a chmod rescue: an executable bit lost
// in transit (copied tree, artifact download) is repaired in place
// rather than triggering a re-download.
const ALLOWED = new Set(['donsetch','donsetch.exe','bladebro','bladebro.exe','libonnxruntime.so',
  'libonnxruntime.dylib','pdfium.dll','onnxruntime.dll','msvcp140.dll','msvcp140_1.dll',
  'vcruntime140.dll','vcruntime140_1.dll']);

const DARWIN_ASSETS = new Set(['donsetch-darwin-arm64.tar.gz', 'donsetch-darwin-x64.tar.gz']);
const DARWIN_FILES = ['donsetch', 'bladebro', 'libonnxruntime.dylib'];
const darwinPins = new Map();

function validPin(pin) {
  const digest = s => typeof s === 'string' && /^[a-f0-9]{64}$/.test(s);
  return digest(pin?.sha256) && pin.files &&
    Object.entries(pin.files).every(([name, hash]) => ALLOWED.has(name) && digest(hash));
}

// Pins belong beside the trusted package, never in the binary directory or
// user cache. A read-only package needs one registry lookup per process.
async function darwinPin(pkgDir, asset, { version, commit }, invalid) {
  const file = path.join(pkgDir, `.${asset}.${version}.${commit}.json`);
  if (darwinPins.has(file)) return darwinPins.get(file);
  const dir = fs.lstatSync(pkgDir);
  const pkg = fs.lstatSync(path.join(pkgDir, 'package.json'));
  const trusted = dir.isDirectory() && pkg.isFile() && dir.uid === pkg.uid &&
    !((dir.mode | pkg.mode) & 0o022);
  const cached = trusted && fs.lstatSync(file, { throwIfNoEntry: false });
  let meta;
  if (cached) {
    if (!cached.isFile() || cached.uid !== pkg.uid || (cached.mode & 0o022) ||
        cached.nlink !== 1 || cached.size > 2 * 1024 * 1024) throw invalid;
    try { meta = JSON.parse(fs.readFileSync(file, 'utf8')); }
    catch (err) { throw Object.assign(err, { integrity: true }); }
  } else {
    if (process.env.DONSETCH_SKIP_DOWNLOAD === '1') return null;
    meta = await require('./install.js').fetchDarwinRelease(version);
  }
  const release = meta?.donsetchRelease;
  const pin = release?.assets?.[asset];
  if (meta?.name !== 'donsetch' || meta.version !== `${version}-darwin.0` ||
      release?.version !== version || release.commit !== commit || !validPin(pin) ||
      Object.keys(pin.files).length !== DARWIN_FILES.length ||
      !DARWIN_FILES.every(name => Object.hasOwn(pin.files, name))) throw invalid;
  if (!cached && trusted && (dir.mode & 0o200) && pkg.uid === process.getuid?.()) {
    const tmp = `${file}.${crypto.randomBytes(8).toString('hex')}`;
    const record = { name: meta.name, version: meta.version,
      donsetchRelease: { version, commit, assets: { [asset]: pin } } };
    try {
      fs.writeFileSync(tmp, JSON.stringify(record), { flag: 'wx', mode: 0o644 });
      fs.renameSync(tmp, file);
    } catch (err) {
      if (err.code !== 'EEXIST') fs.rmSync(tmp, { force: true });
      if (!['EACCES', 'EPERM', 'EROFS'].includes(err.code)) throw err;
    }
  }
  darwinPins.set(file, pin);
  return pin;
}

async function releasePin(pkgDir, asset, platform = process.platform) {
  const meta = JSON.parse(fs.readFileSync(path.join(pkgDir, 'package.json'), 'utf8'));
  const manifest = meta.donsetchRelease;
  const pin = manifest?.assets?.[asset];
  if (manifest?.version === meta.version && validPin(pin)) return pin;
  const invalid = Object.assign(
    new Error(`missing or invalid pinned SHA256 for ${asset} in donsetch@${meta.version}`),
    { integrity: true }
  );
  if (manifest?.version !== meta.version || !manifest?.assets ||
      typeof manifest.assets !== 'object' || Array.isArray(manifest.assets) ||
      Object.hasOwn(manifest.assets, asset) || platform !== 'darwin' || !DARWIN_ASSETS.has(asset) ||
      !Array.isArray(manifest.deferred) || !manifest.deferred.includes(asset) || meta.name !== 'donsetch' ||
      typeof meta.version !== 'string' || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(meta.version) ||
      typeof manifest.commit !== 'string' || !/^[a-f0-9]{40}$/.test(manifest.commit)) throw invalid;
  return darwinPin(pkgDir, asset, manifest, invalid);
}

function fileHash(p) {
  const st = fs.lstatSync(p);
  if (!st.isFile() || st.size > 512 * 1024 * 1024) throw new Error('invalid payload file');
  const fd = fs.openSync(p, 'r');
  const hash = crypto.createHash('sha256');
  const buf = Buffer.allocUnsafe(256 * 1024);
  try {
    let count;
    while ((count = fs.readSync(fd, buf)) > 0) hash.update(buf.subarray(0, count));
    return hash.digest('hex');
  } finally {
    fs.closeSync(fd);
  }
}

function matchesPin(dir, binary, pin) {
  try {
    return Object.hasOwn(pin.files, binary) && !fs.lstatSync(dir).isSymbolicLink() &&
      Object.entries(pin.files).every(([name, hash]) => fileHash(path.join(dir, name)) === hash);
  } catch { return false; }
}

async function usableLocal(p, pkgDir) {
  if (!fs.existsSync(p)) return false;
  const arch = process.platform === 'win32' ? 'x64' : process.arch;
  const pin = await releasePin(pkgDir, `donsetch-${process.platform}-${arch}.tar.gz`);
  if (!pin || !matchesPin(path.dirname(p), BINARY_NAME, pin)) return false;
  if (isExecutableFile(p)) return true;
  if (process.platform !== 'win32') {
    try {
      fs.chmodSync(p, 0o755);
    } catch (_) {/* fall through to the recheck */}
  }
  return isExecutableFile(p);
}

// True when install.js could write into <pkgDir>/binaries. A missing
// directory is judged by its parent.
function targetWritable(pkgDir) {
  const binDir = path.join(pkgDir, 'binaries');
  try {
    if (fs.existsSync(binDir)) {
      fs.accessSync(binDir, fs.constants.W_OK);
      return true;
    }
    fs.accessSync(pkgDir, fs.constants.W_OK);
    return true;
  } catch (_) {
    return false;
  }
}

// The one explicit override. Invalid values fail loudly: a DONSETCH_BINARY
// that names nothing is a config bug, not a fall-through case.
function overrideBinary() {
  const over = process.env.DONSETCH_BINARY;
  if (!over) return null;
  if (!path.isAbsolute(over)) throw new Error('DONSETCH_BINARY must be absolute');
  const p = path.resolve(over);
  if (!isExecutableFile(p)) {
    throw new Error(
      `DONSETCH_BINARY is set to ${p}, which is not an executable file. ` +
        `Unset it or point it at a donsetch binary.`
    );
  }
  console.error(`donsetch: explicit DONSETCH_BINARY override, SHA256 ${fileHash(p)}`);
  return { path: p, source: 'env' };
}

// An already-installed donsetch outside this package: PATH entries
// (skipping empty ones, which mean the current directory), then the
// cargo bin directories even when they are not on PATH.
function findExistingBinary(opts) {
  const pkgDir = opts.pkgDir;

  const over = overrideBinary();
  if (over) return over;

  const banned = new Set([real(path.join(pkgDir, 'bin', 'donsetch.js')), real(cachedBinary(pkgDir))]);
  if (opts.self) banned.add(real(opts.self));
  const pkgRoot = real(pkgDir);
  const pkgPrefix = pkgRoot.endsWith(path.sep) ? pkgRoot : pkgRoot + path.sep;

  const candidates = [];
  const seen = new Set();
  const add = (p) => {
    if (!path.isAbsolute(p)) return;
    const r = real(p);
    if (seen.has(r)) return;
    seen.add(r);
    candidates.push({ p, r });
  };

  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (!path.isAbsolute(dir)) continue;
    add(path.join(dir, BINARY_NAME));
  }
  const home = process.env.HOME || process.env.USERPROFILE;
  if (process.env.CARGO_HOME) add(path.join(process.env.CARGO_HOME, 'bin', BINARY_NAME));
  if (home) add(path.join(home, '.cargo', 'bin', BINARY_NAME));

  for (const c of candidates) {
    if (banned.has(c.r)) continue;
    if (c.r === pkgRoot || c.r.startsWith(pkgPrefix)) continue;
    if (!isExecutableFile(c.p)) continue;
    return { path: c.p, source: 'path' };
  }
  return null;
}

function noBinaryMessage(why) {
  return [
    `could not install the donsetch binary and none was found (${why}).`,
    'Options:',
    '  - install under a user-writable prefix:',
    '      npm config set prefix ~/.npm-global && npm install -g donsetch',
    '  - point at a donsetch binary you already have:',
    '      DONSETCH_BINARY=/path/to/donsetch',
    '  - build from source:',
    '      git clone https://github.com/dondai44423/donsetch && cd donsetch && cargo build --release',
  ].join('\n');
}

async function runInstaller(pkgDir, onOutput, binDir, extraOpts = {}) {
  const installScript = path.join(pkgDir, 'install.js');
  if (!fs.existsSync(installScript)) {
    return { ok: false, error: `installer missing: ${installScript}` };
  }
  let install;
  try {
    ({ install } = require(installScript));
  } catch (err) {
    return { ok: false, error: `installer unavailable: ${String(err.message || err).trim()}` };
  }
  if (typeof install !== 'function') {
    return { ok: false, error: `installer exports no install() function: ${installScript}` };
  }
  const log = (line) => {
    if (onOutput) onOutput(String(line) + '\n');
  };
  try {
    const result = await install({ binDir, log, warn: log, ...extraOpts });
    return { ok: true, result };
  } catch (err) {
    if (err.integrity) throw err;
    const lines = String(err.message || err).trim().split('\n');
    return { ok: false, error: (lines[0] || 'installer failed').trim() };
  }
}

async function resolveBinary(opts) {
  const pkgDir = opts.pkgDir;
  const onOutput = opts.onOutput;
  const stream = opts.stream || null;
  const isTty = Boolean(stream && stream.isTTY && process.env.TERM !== 'dumb');
  const pinned = pinnedVersion(pkgDir);

  const over = overrideBinary();
  if (over) return over;

  const local = packageBinary(pkgDir);
  let staleLocal = null;
  if (await usableLocal(local, pkgDir)) {
    if (!needsStampedUpgrade(local, pinned)) {
      return { path: local, source: 'package' };
    }
    staleLocal = local;
  }

  const cached = cachedBinary(pkgDir);
  if (await usableLocal(cached, pkgDir)) return { path: cached, source: 'cache' };

  let why;
  if (process.env.DONSETCH_SKIP_DOWNLOAD === '1') {
    why = 'download skipped (DONSETCH_SKIP_DOWNLOAD=1)';
  } else if (!targetWritable(pkgDir)) {
    why = `${path.join(pkgDir, 'binaries')} is not writable`;
    if (!isTty && onOutput) {
      onOutput('donsetch: first run; installing the verified binary in your user cache...\n');
    }
    const result = await runInstaller(pkgDir, onOutput, path.dirname(cached), {
      stream,
      cacheInstall: true,
    });
    if (await usableLocal(cached, pkgDir)) return { path: cached, source: 'cache' };
    why = result.ok ? 'the installer did not produce the binary' : result.error;
  } else {
    if (!isTty && onOutput) {
      onOutput(
        staleLocal
          ? `donsetch: upgrading package binary to ${pinned}...\n`
          : 'donsetch: first run; downloading the verified binary...\n'
      );
    }
    const result = await runInstaller(pkgDir, onOutput, path.dirname(local), {
      stream,
      cacheInstall: false,
    });
    if (await usableLocal(local, pkgDir) && !needsStampedUpgrade(local, pinned)) {
      return { path: local, source: 'package' };
    }
    why = result.ok ? 'the installer did not produce the binary' : result.error;
  }

  if (staleLocal && await usableLocal(staleLocal, pkgDir)) {
    return existingNotice({ path: staleLocal, source: 'package' }, why, pinned);
  }

  const existing = findExistingBinary({ pkgDir, self: opts.self });
  if (existing) return existingNotice(existing, why, pinned);
  throw new Error(noBinaryMessage(why));
}

function pinnedVersion(pkgDir) {
  try {
    return require(path.join(pkgDir, 'package.json')).version || null;
  } catch (_) {
    return null;
  }
}

function existingNotice(existing, why, pinned) {
  return {
    ...existing,
    notice: `donsetch: package binary unavailable (${why}); using existing binary: ${existing.path} (PATH, package pins ${pinned})`,
  };
}

module.exports = {
  releasePin, matchesPin, fileHash,
  resolveBinary,
  findExistingBinary,
  targetWritable,
  packageBinary,
  cachedBinary,
  compareSemver,
  needsStampedUpgrade,
};

// ── CLI mode ─────────────────────────────────────────────────────
if (require.main === module) {
  const args = process.argv.slice(2);
  const pkgIdx = args.indexOf('--pkg-dir');
  const fileIdx = args.indexOf('--print-file');
  if (pkgIdx < 0) {
    process.stderr.write('usage: resolve-binary.js --pkg-dir <dir> [--print-file <path>]\n');
    process.exit(2);
  }
  const pkgDir = path.resolve(args[pkgIdx + 1] || '');
  const outFile = fileIdx >= 0 ? args[fileIdx + 1] : null;
  resolveBinary({
    pkgDir,
    self: process.argv[1],
    stream: process.stderr.isTTY ? process.stderr : null,
    onOutput: (chunk) => process.stderr.write(chunk),
  })
    .then((resolved) => {
      if (resolved.notice) process.stderr.write(resolved.notice + '\n');
      if (outFile) {
        fs.writeFileSync(outFile, resolved.path + '\n');
      } else {
        process.stdout.write(resolved.path + '\n');
      }
      process.exit(0);
    })
    .catch((err) => {
      process.stderr.write(String(err.message || err) + '\n');
      process.exit(1);
    });
}
