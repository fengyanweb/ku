"""Assemble the synchronous HTTP ABI once at installation, never at user build time.

The template contains only common Stage 0 C11 definitions, no compiled
handlers. The service runtime, parser, resource policy and headers come from
the same pinned C sources as native. Unknown routes always request the full
request representation and are never certified for shortcut dispatch.
"""
from hashlib import sha256
from pathlib import Path

TEMPLATE = "7f3c297dc8d3ec0f84a22d4677cc82bf13269675336df497d0ef8b3dd3d333b9"
EXPECTED = "80007bdfc9cb3631d6633f18ad151a090b6486d0fffc6cf9510a5bbed40ec4e9"
SOURCES = {
    "c_service_output.c": "459ee7c91fcc2e5bfe760ad6cf1939fbcb4cda0ae70337c266f4c87f5b6d39fc",
    "c_http_runtime.c": "d6d956e0072fa5a3b17e80cd50ab409b39ccaa8e1a65b1c8701983650ad1ca80",
    "c_runtime_config.c": "cb0bae3b1a550de267fb48d1b3838e548497b53b1135a1da9abbc0011e583c4a",
    "c_string_slice.c": "6c34a32cd3cfda91db98646af7f95894dfec054ce8fa21aef23925be6bd64fc2",
    "c_http_response_headers.c": "ee26b4a6a63c7aec92b666a6027317e95f5071a72ebf8fb9d753a84e45fa3479",
}
REGISTER = b"""static KuHttpServer* ku_http_server_add_route(KuHttpServer* s,KuString method,KuString path,void* invoke,void* env,int arity,int returns_result) {
  return ku_http_server_add_route_impl(s,method,path,invoke,env,arity,returns_result,(KuHttpViewInvoke){0});
}
"""
BRIDGE = b"""/* The entry signatures are identical to sync response dispatch.
   The runtime owns method and path after registration. No captured env. */
static inline void ku_stage_http_register_plain(KuHttpServer* s, KuString method, KuString path,
    KuStruct___ku_http_response (*callback)(void*)) {
  (void)ku_http_server_add_route(s, method, path, (void*)callback, NULL, 0, 0);
}
static inline void ku_stage_http_register_owned(KuHttpServer* s, KuString method, KuString path,
    KuStruct___ku_http_response (*callback)(void*, KuStruct___ku_http_request)) {
  (void)ku_http_server_add_route(s, method, path, (void*)callback, NULL, 1, 0);
}
"""


def _check(raw, expected, name):
    if sha256(raw).hexdigest() != expected:
        raise ValueError(f"review changed HTTP runtime input: {name}")
    return raw


def copy_http(backend, runtime):
    header = "ku_stage_http.h"
    # Reinstalling an existing SDK has no dependency on a source checkout.
    if (backend / header).is_file():
        raw = (backend / header).read_bytes()
    else:
        template = Path(__file__).with_name("sync-http.in")
        raw = _check(template.read_bytes(), TEMPLATE, template.name)
        for filename, digest in SOURCES.items():
            source = _check((backend / filename).read_bytes(), digest, filename)
            raw = raw.replace(f"/* @{filename} */".encode(), source, 1)
        raw = raw.replace(REGISTER, REGISTER + BRIDGE, 1)
    (runtime / header).write_bytes(_check(raw, EXPECTED, header))
