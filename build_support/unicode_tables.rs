//! Derive Ku's native C tables from the same Rust Unicode implementation
//! as the interpreter, once when Cargo builds Ku instead of once per program.
use std::{fmt::Write, fs, path::Path};

type Mapping = Vec<(u32, Vec<u32>)>;
type Ranges = Vec<(u32, u32, u8)>;

struct Tables {
    lower: Mapping,
    upper: Mapping,
    context: Ranges,
    whitespace: Ranges,
}

fn range_push(ranges: &mut Ranges, cp: u32, kind: u8) {
    if kind == 0 {
        return;
    }
    if let Some((_, last, previous)) = ranges.last_mut() {
        if *last + 1 == cp && *previous == kind {
            *last = cp;
            return;
        }
    }
    ranges.push((cp, cp, kind));
}

pub fn generate(out_dir: &Path) {
    let mut tables = Tables {
        lower: Vec::new(),
        upper: Vec::new(),
        context: Vec::new(),
        whitespace: Vec::new(),
    };
    for cp in 0..=0x10ffff {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        for (mapping, value) in [
            (&mut tables.lower, c.to_lowercase().collect::<Vec<_>>()),
            (&mut tables.upper, c.to_uppercase().collect::<Vec<_>>()),
        ] {
            if value.as_slice() != [c] {
                mapping.push((cp, value.into_iter().map(u32::from).collect()));
            }
        }
        range_push(&mut tables.whitespace, cp, u8::from(c.is_whitespace()));
        // Stable Rust does not expose Case_Ignorable/Cased. Ask its full
        // string conversion in two contexts instead of importing another
        // Unicode version or using unstable APIs. Overlapping properties
        // (e.g. U+0345) must be classified as ignorable first.
        let preceding = format!("A{c}Σ.").to_lowercase().ends_with("ς.");
        let following = format!("AΣ{c}.").to_lowercase().chars().nth(1) == Some('σ');
        let class = match (preceding, following) {
            (true, false) => 1, // Case_Ignorable, including cased overlaps.
            (true, true) => 2,  // Non-ignorable cased character.
            (false, false) => 0,
            (false, true) => unreachable!("inconsistent Unicode sigma contexts"),
        };
        range_push(&mut tables.context, cp, class);
    }
    let mut spaces = String::new();
    let mut casing = String::new();
    emit_ranges(&mut spaces, "ku_unicode_space", &tables.whitespace);
    emit_ranges(&mut casing, "ku_unicode_context", &tables.context);
    emit_mapping(&mut casing, "ku_unicode_lower", &tables.lower);
    emit_mapping(&mut casing, "ku_unicode_upper", &tables.upper);
    fs::write(out_dir.join("ku_unicode_space.inc"), spaces).expect("write Unicode spaces");
    fs::write(out_dir.join("ku_unicode_case.inc"), casing).expect("write Unicode casing");
}

fn emit_ranges(out: &mut String, name: &str, ranges: &Ranges) {
    out.push_str(&format!("static const KuUnicodeRange {name}[]={{\n"));
    for &(first, last, kind) in ranges {
        out.push_str(&format!("  {{{first}u,{last}u,{kind}u}},\n"));
    }
    out.push_str("};\n");
}

fn emit_mapping(out: &mut String, name: &str, mapping: &Mapping) {
    let mut values: Vec<u32> = Vec::new();
    out.push_str(&format!("static const KuUnicodeMap {name}[]={{\n"));
    for (cp, result) in mapping {
        out.push_str(&format!(
            "  {{{cp}u,{}u,{}u}},\n",
            values.len(),
            result.len()
        ));
        values.extend(result.iter().copied());
    }
    out.push_str("};\n");
    let mut text = format!("static const uint32_t {name}_values[]={{\n");
    for chunk in values.chunks(16) {
        for value in chunk {
            write!(&mut text, "{value}u,").expect("writing Unicode scalar");
        }
        text.push('\n');
    }
    text.push_str("};\n");
    out.push_str(&text);
}
