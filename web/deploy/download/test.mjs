import assert from 'node:assert/strict';
import fs from 'node:fs';
const data = JSON.parse(fs.readFileSync(process.argv[2]));
const tag = data.tag_name;
assert(!data.draft && !data.prerelease && data.published_at);
const base = 'https://ku-lang.com/download/' + tag + '/';
for (const [idx, status] of [
  'ok',
  'missing',
  'bad-length',
  'offline',
  'timeout',
].entries()) {
  const w = (await import('./worker.mjs?test=' + idx)).default;
  for (const a of data.assets) {
    let probes = 0;
    globalThis.fetch = async (url, opts) => {
      assert.equal(opts.method, 'HEAD');
      assert.equal(
        url,
        'https://kudl.baiduc.fun/ku/available/' +
          tag +
          '/' +
          a.name +
          '/status',
      );
      probes++;
      if (status === 'offline') throw Error('offline');
      if (status === 'timeout')
        return new Promise((_, fail) =>
          opts.signal.addEventListener('abort', fail),
        );
      return new Response(null, {
        status: status === 'missing' ? 404 : 200,
        headers: { 'Content-Length': status === 'bad-length' ? 123 : a.size },
      });
    };
    for (const country of ['US', undefined, 'CN', 'CN', 'JP']) {
      const r = await w.fetch({
        url: base + a.name,
        cf: { country },
        method: 'GET',
      });
      assert.equal(r.status, 302);
      assert.match(r.headers.get('cache-control'), /no-store/);
      assert.equal(
        r.headers.get('Location'),
        country === 'CN' && status === 'ok'
          ? 'https://kudl.baiduc.fun/ku/releases/' + tag + '/' + a.name
          : a.browser_download_url,
      );
    }
    assert.equal(probes, 1);
    if (status === 'timeout') break;
  }
  for (const bad of [
    '__proto__',
    'constructor',
    'x/../missing',
    '%2Efoo',
    'a/b',
    'ku-dev.zip',
  ])
    assert.equal(
      (await w.fetch({ url: base + bad, method: 'GET' })).status,
      404,
    );
  assert.equal(
    (await w.fetch({ url: base + 'SHA256SUMS', method: 'POST' })).status,
    405,
  );
  console.log(status, 'ok');
}
