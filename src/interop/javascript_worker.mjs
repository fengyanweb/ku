import { openSync, readSync, writeSync } from "node:fs";
import { pathToFileURL } from "node:url";

function openChannel() {
    if (process.platform !== "win32") return 3;
    const prefix = "\\\\.\\pipe\\ku-js-";
    const name = process.argv[4];
    if (!name?.startsWith(prefix) || !/^[0-9a-f]{32}$/.test(name.slice(prefix.length))) {
        process.exit(72); // The launch arguments did not identify a private pipe.
    }
    try {
        return openSync(name, "r+");
    } catch (error) {
        // Report only a fixed bootstrap status before a channel exists.
        if (error?.code === "ENOENT") process.exit(73);
        if (error?.code === "EINVAL") process.exit(74);
        if (error?.code === "EACCES" || error?.code === "EPERM") process.exit(75);
        process.exit(76);
    }
}

const channel = openChannel();
const limit = 16 * 1024 * 1024;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function read(size) {
    const bytes = Buffer.allocUnsafe(size);
    let offset = 0;
    while (offset < size) {
        const count = readSync(channel, bytes, offset, size - offset, null);
        if (count === 0) throw new Error("incomplete JavaScript request");
        offset += count;
    }
    return bytes;
}

function write(bytes) {
    let offset = 0;
    while (offset < bytes.length) {
        const count = writeSync(channel, bytes, offset, bytes.length - offset);
        if (count === 0) throw new Error("could not write JavaScript response");
        offset += count;
    }
}

function readArguments() {
    const count = read(1)[0];
    if (count > 32) throw new Error("too many JavaScript arguments");
    const args = [];
    let used = 0;
    for (let index = 0; index < count; ++index) {
        const field = read(9);
        const integer = field.readBigInt64LE(1);
        switch (field[0]) {
            case 0:
                args.push(null);
                break;
            case 1:
                args.push(
                    integer >= BigInt(Number.MIN_SAFE_INTEGER) &&
                    integer <= BigInt(Number.MAX_SAFE_INTEGER)
                        ? Number(integer)
                        : integer,
                );
                break;
            case 2:
                if (integer < 0 || integer > BigInt(limit - used)) {
                    throw new Error("JavaScript argument byte limit exceeded");
                }
                used += Number(integer);
                args.push(utf8.decode(read(Number(integer))));
                break;
            case 3:
                args.push(integer === 1n);
                break;
            default:
                throw new Error("unsupported JavaScript argument type");
        }
    }
    return args;
}

function encode(status, value) {
    const field = Buffer.alloc(10);
    field[0] = status;
    let text;
    if (typeof value === "string") {
        const size = Buffer.byteLength(value, "utf8");
        if (size > limit) throw new Error("JavaScript result byte limit exceeded");
        field[1] = 2;
        field.writeBigUInt64LE(BigInt(size), 2);
        text = Buffer.from(value, "utf8");
    } else if (value === null) {
        field[1] = 0;
    } else if (typeof value === "boolean") {
        field[1] = 3;
        field.writeBigUInt64LE(value ? 1n : 0n, 2);
    } else if (typeof value === "bigint" || Number.isSafeInteger(value)) {
        field[1] = 1;
        const integer = BigInt(value);
        if (integer < -(1n << 63n) || integer > (1n << 63n) - 1n) {
            throw new Error("JavaScript result must fit a Ku int");
        }
        field.writeBigInt64LE(integer, 2);
    } else {
        throw new Error("JavaScript interop requires a synchronous scalar result");
    }
    return [field, text];
}

function messageFor(error) {
    try {
        return String(error).slice(0, 4096);
    } catch {
        return "JavaScript library call failed";
    }
}

let response;
try {
    const args = readArguments();
    if (Number.parseInt(process.versions.node, 10) < 20) {
        throw new Error("JavaScript interop requires Node.js 20 or later");
    }
    const unit = await import(pathToFileURL(process.argv[2]).href);
    const name = process.argv[3];
    const owner = Object.hasOwn(unit, name) ? unit : unit.default;
    const method = owner != null && Object.hasOwn(owner, name) ? owner[name] : undefined;
    if (typeof method !== "function") {
        throw new Error(`JavaScript function '${name}' is not exported`);
    }
    response = encode(0, Reflect.apply(method, undefined, args));
} catch (error) {
    response = encode(1, messageFor(error));
}
write(response[0]);
if (response[1]) write(response[1]);
process.exit(0);
