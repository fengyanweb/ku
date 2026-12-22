"""Package the bootstrap scalar runtime. Never invoked by the installed compiler."""
from hashlib import sha256
from pathlib import Path


def copy_numeric(backend, runtime):
    """backend = src/backend. Only the originally checked C snippets are exported."""
    backend = Path(backend)
    runtime = Path(runtime)

    def checked(source, begin, end, expected, include_begin=False):
        data = (backend / source).read_bytes().replace(b"\r\n", b"\n")
        left = data.index(begin) + (0 if include_begin else len(begin))
        block = data[left:data.index(end, left)]
        digest = sha256(block).hexdigest()
        if digest != expected:
            raise ValueError(f"{source}: review changed Ku numeric runtime ({digest})")
        return block

    if not (backend / "c.rs").exists():
        for name, digest in [
            ("checked_int.h", "93d5ec8fc406331561ac18bc3ff397c168e9819056659944ccfe9d60e360c631"),
            ("dtoa.h", "9338c1d51eba068e1b10b029d12d12a116e5a979e6e3a242c6bf269a830e896f"),
        ]:
            data = (backend / name).read_bytes()
            if sha256(data).hexdigest() != digest:
                raise ValueError(f"unexpected packaged runtime {name}")
            (runtime / name).write_bytes(data)
        return
    finite = checked("c.rs", b"#define KU_DTOA_BIG_BASE ", b"static KuError ku_json_error(",
                     "38ed11b996f3ae4c01722c9853fde8781b823ce225d81e0c32ed8fa8a25a614c", True)
    display = checked("c_display.rs", b'const FLOAT_BYTES: &str = r#"', b'"#;',
                      "664816814754419983843a31164397815224ca590aaedbc075133aa82990d93d")
    integer = checked("c_int.rs", b'const CHECKED_INT_RUNTIME: &str = r#"', b'"#;',
                      "93d5ec8fc406331561ac18bc3ff397c168e9819056659944ccfe9d60e360c631")
    runtime.mkdir(parents=True, exist_ok=True)
    (runtime / "checked_int.h").write_bytes(integer)
    (runtime / "dtoa.h").write_bytes(finite + display)
