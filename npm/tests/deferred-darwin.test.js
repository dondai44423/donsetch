'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { chmodSync, readFileSync, readdirSync, writeFileSync } = require('fs');
const { join } = require('path');
const h = require('./helpers.js');

// Exercise resolution in fresh processes on any Unix runner. The registry and
// archive transports are separate so a mirror cannot supply its own hashes.
function fixture(arch = 'arm64') {
  const root = h.scratch('darwin');
  const pkg = h.stagePkg(join(root, 'pkg'));
  chmodSync(pkg, 0o755);
  const archive = h.makeTarball(root, {
    donsetch: h.TARBALL_BINARY, bladebro: 'helper', 'libonnxruntime.dylib': 'runtime',
  });
  const file = join(pkg, 'package.json');
  chmodSync(file, 0o644);
  const base = JSON.parse(readFileSync(file));
  const { version } = base;
  const asset = `donsetch-darwin-${arch}.tar.gz`;
  const pin = base.donsetchRelease.assets[h.assetName()];
  const commit = 'a'.repeat(40);
  base.donsetchRelease = { version, commit, assets: {}, deferred: [asset] };
  const late = { name: 'donsetch', version: `${version}-darwin.0`,
    donsetchRelease: { version, commit, assets: { [asset]: pin } } };
  const preload = join(root, 'mac.js');
  writeFileSync(preload, `
    Object.defineProperty(process, 'platform', { value: 'darwin' });
    Object.defineProperty(process, 'arch', { value: '${arch}' });
    const { Readable } = require('stream');
    require('https').get = (url, options, respond) => {
      console.error('GET ' + url.href);
      const registry = url.href === 'https://registry.npmjs.org/donsetch/${version}-darwin.0';
      if (!registry && url.href !== 'https://mirror.test/v${version}/${asset}') process.exit(9);
      const bytes = registry ? Buffer.from(process.env.RECORD) : require('fs').readFileSync(${JSON.stringify(archive)});
      const response = Readable.from([bytes]);
      response.headers = { location: 'https://other.test' };
      response.statusCode = registry ? Number(process.env.STATUS) : 200;
      respond(response);
      return { setTimeout() {}, on() {} };
    };
  `);
  function run(status = 200, extra = {}) {
    writeFileSync(file, JSON.stringify(base));
    const env = h.cleanEnv({ home: root, extra: {
      DONSETCH_RELEASES_BASE: 'https://mirror.test', RECORD: JSON.stringify(late), STATUS: String(status), ...extra,
    } });
    return h.runNode(['--require', preload, join(pkg, 'resolve-binary.js'), '--pkg-dir', pkg], { env });
  }
  return { pkg, file, base, asset, late, pin, run };
}

test('Mac installation checks the exact release and verifies all files again offline', t => {
  if (!h.IS_POSIX) return t.skip('posix-only fixture');
  const { pkg, file, base, run } = fixture();
  const first = run();
  assert.equal(first.code, 0, first.stderr);
  assert.equal((first.stderr.match(/GET https:\/\/registry/g) || []).length, 1);
  assert.deepEqual(JSON.parse(readFileSync(file)), base);
  const offline = run(404);
  assert.equal(offline.code, 0, offline.stderr);
  assert.doesNotMatch(offline.stderr, /GET /);
  writeFileSync(join(pkg, 'binaries', 'libonnxruntime.dylib'), 'changed');
  const repair = run(404);
  assert.equal(repair.code, 0, repair.stderr);
  assert.equal(readFileSync(join(pkg, 'binaries', 'libonnxruntime.dylib'), 'utf8'), 'runtime');
  const pins = readdirSync(pkg).find(name => name.startsWith('.donsetch-darwin'));
  chmodSync(join(pkg, pins), 0o666);
  assert.equal(run().code, 1, 'never trust a world-writable pin');
});

test('a read-only Mac installation never loads pins from the binary cache', t => {
  if (!h.IS_POSIX || h.SKIP_IF_ROOT) return t.skip('requires non-root Unix permissions');
  const { pkg, asset, base, late, run } = fixture();
  chmodSync(pkg, 0o555);
  t.after(() => chmodSync(pkg, 0o755));
  const first = run();
  assert.equal(first.code, 0, first.stderr);
  assert.equal((first.stderr.match(/GET https:\/\/registry/g) || []).length, 1);
  const cache = require('path').dirname(first.stdout.trim());
  assert.notEqual(cache, join(pkg, 'binaries'));
  const file = `.${asset}.${base.version}.${base.donsetchRelease.commit}.json`;
  writeFileSync(join(cache, file), JSON.stringify(late));
  const offline = run(404);
  assert.equal(offline.code, 1);
  assert.match(offline.stderr, /macOS build .* still pending/);
  const skipped = run(404, { DONSETCH_SKIP_DOWNLOAD: '1' });
  assert.equal(skipped.code, 1);
  assert.doesNotMatch(skipped.stderr, /GET /);
});

test('only a missing, explicitly deferred Mac asset may consult npm', t => {
  if (!h.IS_POSIX) return t.skip('posix-only fixture');
  const { base, asset, pin, run } = fixture('x64');
  const manifest = base.donsetchRelease;
  manifest.deferred = ['donsetch-darwin-arm64.tar.gz'];
  const wrongArch = run();
  assert.equal(wrongArch.code, 1);
  assert.doesNotMatch(wrongArch.stderr, /GET /);
  manifest.deferred = [asset];
  manifest.assets[asset] = null;
  const malformed = run();
  assert.equal(malformed.code, 1);
  assert.doesNotMatch(malformed.stderr, /GET /);
  delete manifest.assets[asset];
  assert.match(run(404).stderr, /macOS build .* still pending/);
  const redirect = run(302);
  assert.equal(redirect.code, 1);
  assert.doesNotMatch(redirect.stderr, /GET https:\/\/other/);
  manifest.commit = 'short';
  assert.doesNotMatch(run().stderr, /GET /);
  manifest.assets[asset] = pin;
  const direct = run();
  assert.equal(direct.code, 0, direct.stderr);
  assert.doesNotMatch(direct.stderr, /GET https:\/\/registry/);
});

test('Mac registry pins bind both versions, the package, source and exact payload', t => {
  if (!h.IS_POSIX) return t.skip('posix-only fixture');
  const { late, pin, run } = fixture('x64');
  for (const [object, key, value] of [
    [late, 'name', 'other'], [late, 'version', 'latest'],
    [late.donsetchRelease, 'commit', 'b'.repeat(40)], [late.donsetchRelease, 'version', '0.0.0'],
    [pin, 'sha256', 'bad'], [pin.files, 'bladebro', undefined],
  ]) {
    const saved = object[key];
    object[key] = value;
    const result = run();
    assert.equal(result.code, 1);
    assert.match(result.stderr, /invalid pinned SHA256/);
    assert.doesNotMatch(result.stderr, /GET https:\/\/mirror/);
    object[key] = saved;
  }
  pin.files.bladebro = 'b'.repeat(64);
  assert.match(run().stderr, /file digest mismatch/);
});
