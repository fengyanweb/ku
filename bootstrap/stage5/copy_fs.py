"""Package the production filesystem providers for Stage 5."""

from hashlib import sha256
from pathlib import Path


def copy_fs(backend, runtime):
    """Use reviewed compiler source, or the same bytes from a packaged kit."""
    backend = Path(backend)
    runtime = Path(runtime)
    copy_read_dir(backend, runtime)
    for name, digest in (
        ("c_fs_is_file.c", "1ea09e4a3850ee09d5d981cac76d717e5ab3ddab401545e577a31f38b089c2c1"),
        ("c_fs_kind.c", "0316b65cea2a20aaa79f400f856f1d9de8b6d131718f3133c1d6f007e1cc875d"),
    ):
        payload = (backend / name).read_bytes().replace(b"\r\n", b"\n")
        if sha256(payload).hexdigest() != digest:
            raise ValueError(f"review the changed native filesystem predicate {name}")
        (runtime / name).write_bytes(payload)
    source = backend / "c.rs"
    if source.is_file():
        data = source.read_bytes().replace(b"\r\n", b"\n")

        def block(signature):
            start = data.index(b'r#"' + signature) + 3
            return data[start:data.index(b'"#,', start)]

        marker = b"static bool ku_fs_exists_native_impl("
        if data.count(b'r#"' + marker) != 1:
            raise ValueError("expected one native fs.exists runtime block")
        exists = block(marker)
        write = block(b"static bool ku_fs_write_validate(") + block(b"static KuResult_null ku_fs_write(")
    else:
        exists = (backend / "c_fs_exists.c").read_bytes().replace(b"\r\n", b"\n")
        write = (backend / "c_fs_write.c").read_bytes()
    mkdir = (backend / "c_fs_mkdir.c").read_bytes().replace(b"\r\n", b"\n")
    temp = (backend / "c_fs_temp.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(temp).hexdigest() != "91973e46189c71f87b5f7774d9110bcd61009f6d6bad6ace05ff1d91797a4bcf":
        raise ValueError("review the changed native fs.temp_dir/fs.temp_file runtime")
    remove = (backend / "c_fs_remove.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(remove).hexdigest() != "63051e725b4441f403f2ae602b05789b26c9156d317626a329d2d4db88a49e5f":
        raise ValueError("review the changed native fs.remove_file/fs.remove_empty_dir runtime")
    copy = (backend / "c_fs_copy.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(copy).hexdigest() != "223871a023f4490ba5de12bf687d369e40eca39cf7f4857204ee1123deed8335":
        raise ValueError("review the changed native fs.copy_new runtime")
    move = (backend / "c_fs_move.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(move).hexdigest() != "33ee095051e0e2b8e7664cb11bce0f4aae96b70a80e1ba0d5c99a9b11cb02222":
        raise ValueError("review the changed native fs.move_new runtime")
    publish = (backend / "c_fs_publish.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(exists).hexdigest() != "62837275488b690bb9eb486775c02f74a2f354ffac5949cd41b2f6e81174a700":
        raise ValueError("review the changed native fs.exists runtime")
    if sha256(write).hexdigest() != "5d67f0dbdbbacea3a595e112976ab725e78ea188fcda174e060b0925b1bac835":
        raise ValueError("review the changed native fs.write runtime")
    if sha256(mkdir).hexdigest() != "b696ce1cea1a9c0b2b07739e0480534b7bb70f5678ca31b896daaab0657c6c6d":
        raise ValueError("review the changed native fs.mkdir runtime")
    if sha256(publish).hexdigest() != "024fcdc4549172aad44e3746631e5280c8eb520281de3877ad0f759e4c6225c4":
        raise ValueError("review the changed native fs.write_new/fs.write_pair runtime")
    runtime.mkdir(parents=True, exist_ok=True)
    (runtime / "c_fs_exists.c").write_bytes(exists)
    (runtime / "c_fs_write.c").write_bytes(write)
    (runtime / "c_fs_mkdir.c").write_bytes(mkdir)
    (runtime / "c_fs_temp.c").write_bytes(temp)
    (runtime / "c_fs_remove.c").write_bytes(remove)
    (runtime / "c_fs_copy.c").write_bytes(copy)
    (runtime / "c_fs_move.c").write_bytes(move)
    (runtime / "c_fs_publish.c").write_bytes(publish)


def copy_read_dir(backend, runtime):
    backend = Path(backend)
    runtime = Path(runtime)
    source = backend / "c.rs"
    if source.is_file():
        data = source.read_bytes().replace(b"\r\n", b"\n")
        marker = b'r#"typedef struct KuFsDirBuilder {'
        if data.count(marker) != 1:
            raise ValueError("expected one native fs.read_dir runtime block")
        start = data.index(marker) + 3
        payload = data[start:data.index(b'"#,', start)]
    else:
        payload = (backend / "c_fs_read_dir.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(payload).hexdigest() != "e9b10b457123c4af624d774f3cc9336ff70066e3e373d1ebdbf4b3b02fd7d25e":
        raise ValueError("review the changed native fs.read_dir runtime")
    runtime.mkdir(parents=True, exist_ok=True)
    (runtime / "c_fs_read_dir.c").write_bytes(payload)
