// Only public, verified release objects. Keep previous releases when adding new ones.
// prepare.py reads this generated literal as JSON, including quoted keys.
// prettier-ignore
const catalog = {
  'v0.0.21': {
    'ku-0.0.21-macos-arm64.tar.gz': 69443531,
    'ku-0.0.21-linux-x64-gnu.tar.gz': 82202816,
    'ku-0.0.21-windows-x64-msvc.zip': 71710187,
    'ku-0.0.21-windows-x64-gnu.zip': 79788326,
    'ku-0.0.21-macos-arm64.tar.gz.manifest.json': 65595,
    'ku-0.0.21-linux-x64-gnu.tar.gz.manifest.json': 66377,
    'ku-0.0.21-windows-x64-msvc.zip.manifest.json': 66425,
    'ku-0.0.21-windows-x64-gnu.zip.manifest.json': 66561,
    'SHA256SUMS': 916,
    'ku-language-0.0.21.vsix': 77422
  },
  "v0.0.22": {
    "SHA256SUMS": 916,
    "ku-0.0.22-linux-x64-gnu.tar.xz": 59467500,
    "ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json": 58962,
    "ku-0.0.22-macos-arm64.tar.xz": 43793704,
    "ku-0.0.22-macos-arm64.tar.xz.manifest.json": 54449,
    "ku-0.0.22-windows-x64-gnu.zip": 80764408,
    "ku-0.0.22-windows-x64-gnu.zip.manifest.json": 57502,
    "ku-0.0.22-windows-x64-msvc.zip": 72878938,
    "ku-0.0.22-windows-x64-msvc.zip.manifest.json": 57389,
    "ku-language-0.0.22.vsix": 85015
  }
};
const gh = 'https://github.com/fengyanweb/ku/releases/';
const cn = 'https://kudl.baiduc.fun/';
const host = 'https://ku-lang.com/';
const recent = new Map();
async function available(url, size) {
  const cached = recent.get(url);
  if (cached && cached.until > Date.now()) return cached.ok;
  let ok = false;
  const ac = new AbortController();
  const id = setTimeout(() => ac.abort(), 1800);
  try {
    const r = await fetch(url, {
      method: 'HEAD',
      redirect: 'manual',
      signal: ac.signal,
      headers: { 'Accept-Encoding': 'identity' },
    });
    ok = r.status === 200 && Number(r.headers.get('content-length')) === size;
  } catch {
  } finally {
    clearTimeout(id);
  }
  recent.set(url, { ok, until: Date.now() + (ok ? 60000 : 8000) });
  return ok;
}
// Compatibility bridge for the existing static-only deployment. Remove the two
// install routes once Downloads.astro containing data-ku-sources ships.
// prepare.py verifies the exact generated compatibility hook in this function.
// prettier-ignore
async function install(request, zh) {
  const headers = new Headers(request.headers);
  for (const name of ['if-modified-since','if-none-match','range','if-range']) headers.delete(name);
  const origin = await fetch(new Request(request,{headers}));
  if (request.method !== 'GET' || origin.status !== 200 || !origin.headers.get('content-type')?.includes('text/html')) return origin;
  const prefix = gh+'download/';
  let matched = null;
  const page = new HTMLRewriter()
    .on('a[href]', {element(a) {
      const href = a.getAttribute('href');
      if (!href.startsWith(prefix)) return;
      const [tag, name, ...extra] = href.slice(prefix.length).split('/');
      if (extra.length || !Object.hasOwn(catalog,tag) || !Object.hasOwn(catalog[tag],name)) return;
      matched = tag;
      a.setAttribute('href', host+'download/'+tag+'/'+name);
    }})
    .on('div.not-content > details > summary', {element(s) {
      if (!matched) return;
      const release = matched;
      matched = null;
      const label = zh ? '\u4e2d\u56fd\u5927\u9646\u955c\u50cf' : 'Mainland China mirror';
      const cls = (s.getAttribute('class') || '').split(' ').find(c=>/^astro-[a-z0-9]+$/.test(c));
      const attr = cls ? ' class="'+cls+'"' : '';
      s.after('<p data-ku-sources'+attr+'><a'+attr+' href="'+cn+'">'+label+'</a> &middot; <a'+attr+' href="'+gh+'tag/'+release+'">GitHub Releases</a></p>',{html:true});
    }}).transform(origin);
  for (const h of ['etag','last-modified','content-length','content-md5']) page.headers.delete(h);
  return page;
}
export default {
  async fetch(request) {
    const url = new URL(request.url);
    const p = url.pathname;
    if (
      url.origin === host.slice(0, -1) &&
      (p === '/zh-cn/docs/install/' || p === '/en/docs/install/')
    )
      return install(request, p.startsWith('/zh-cn/'));
    if (!p.startsWith('/download/') && url.origin === host.slice(0, -1))
      return fetch(request);
    const [, dir, version, file, ...more] = p.split('/');
    if (
      dir !== 'download' ||
      more.length ||
      !Object.hasOwn(catalog, version) ||
      !Object.hasOwn(catalog[version], file)
    )
      return new Response('Not found', { status: 404 });
    if (!['HEAD', 'GET'].includes(request.method))
      return new Response(null, {
        status: 405,
        headers: { Allow: 'GET, HEAD' },
      });
    const target = version + '/' + file;
    const mirror = cn + 'ku/releases/' + target;
    const useCN =
      request.cf?.country === 'CN' &&
      (await available(
        cn + 'ku/available/' + target + '/status',
        catalog[version][file],
      ));
    return new Response(null, {
      status: 302,
      headers: {
        Location: useCN ? mirror : gh + 'download/' + target,
        'Cache-Control': 'private, no-store, max-age=0',
        'CDN-Cache-Control': 'no-store',
        Vary: 'CF-IPCountry',
      },
    });
  },
};
// Ku release v0.0.22 5251f4c1524ae4073903d7054c600d242677b9b7 df30de5efab79f520d0cdc75f0394f8256e40f683140a5e5b0a0d73400dc87a0
