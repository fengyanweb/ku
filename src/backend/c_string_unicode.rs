//! Locale-independent C string transforms using tables from the compiler
//! build. Include only the fragments used by this particular program.
use super::output::COutput;
use crate::error::KuResult;

const SPACE_TABLE: &str = include_str!(concat!(env!("OUT_DIR"), "/ku_unicode_space.inc"));
const CASE_TABLES: &str = include_str!(concat!(env!("OUT_DIR"), "/ku_unicode_case.inc"));

pub(super) fn emit(
    out: &mut COutput,
    trim: bool,
    casing: bool,
    recoverable_alloc: bool,
) -> KuResult<()> {
    if !trim && !casing {
        return Ok(());
    }
    out.check()?;
    out.push_str(&format!(
        "/* Rust Unicode {}.{}.{}; no locale or runtime library. */\n",
        char::UNICODE_VERSION.0,
        char::UNICODE_VERSION.1,
        char::UNICODE_VERSION.2
    ));
    out.push_str(BASE);
    if trim {
        out.push_str(SPACE_TABLE);
        out.push_str(TRIM);
    }
    if casing {
        out.push_str(CASE_TABLES);
        out.push_str(CASE_SCAN);
        if recoverable_alloc {
            out.push_str("    if(!pass){result=ku_string_alloc(length);if(length&&!result.ptr)return result;}\n");
        } else {
            out.push_str("    if(!pass)result=ku_string_alloc(length);\n");
        }
        out.push_str(CASE_END);
    }
    out.check()
}

const BASE: &str = include_str!("c_string_unicode_base.c");

const TRIM: &str = include_str!("c_string_unicode_trim.c");

const CASE_SCAN: &str = r#"
static const KuUnicodeMap* ku_unicode_mapping(const KuUnicodeMap* table,size_t count,uint32_t cp) {
  size_t lo=0,hi=count;
  while(lo<hi){size_t mid=lo+(hi-lo)/2u;if(table[mid].codepoint<cp)lo=mid+1u;else hi=mid;}
  return lo<count&&table[lo].codepoint==cp?table+lo:NULL;
}
static size_t ku_unicode_width(uint32_t cp){return cp<0x80u?1u:cp<0x800u?2u:cp<0x10000u?3u:4u;}
static void ku_unicode_write(uint8_t* out,size_t* at,uint32_t cp){
  if(cp<0x80u)out[(*at)++]=(uint8_t)cp;
  else if(cp<0x800u){out[(*at)++]=(uint8_t)(0xc0u|(cp>>6));out[(*at)++]=(uint8_t)(0x80u|(cp&63u));}
  else if(cp<0x10000u){out[(*at)++]=(uint8_t)(0xe0u|(cp>>12));out[(*at)++]=(uint8_t)(0x80u|((cp>>6)&63u));out[(*at)++]=(uint8_t)(0x80u|(cp&63u));}
  else{out[(*at)++]=(uint8_t)(0xf0u|(cp>>18));out[(*at)++]=(uint8_t)(0x80u|((cp>>12)&63u));out[(*at)++]=(uint8_t)(0x80u|((cp>>6)&63u));out[(*at)++]=(uint8_t)(0x80u|(cp&63u));}
}
static KuString ku_string_unicode_case(KuString s,int upper) {
  const KuUnicodeMap* table=upper?ku_unicode_upper:ku_unicode_lower;
  size_t count=upper?sizeof(ku_unicode_upper)/sizeof(*ku_unicode_upper):sizeof(ku_unicode_lower)/sizeof(*ku_unicode_lower);
  const uint32_t* values=upper?ku_unicode_upper_values:ku_unicode_lower_values;
  KuString result={0};size_t length=0;
  for(unsigned pass=0;pass<2u;pass++){
    size_t at=0,out=0,fuel=0;int preceded=0;
    while(at<s.len){
      if(!ku_unicode_continue(&fuel)){ku_string_drop(&result);return (KuString){0};}
      uint32_t cp=ku_unicode_read(s,&at),single=cp;
      const KuUnicodeMap* mapping=ku_unicode_mapping(table,count,cp);
      const uint32_t* mapped=mapping?values+mapping->offset:&single;
      size_t mapped_count=mapping?mapping->length:1u;
      if(!upper&&cp==0x3a3u&&preceded){
        size_t look=at;int followed=0;
        while(look<s.len){
          if(!ku_unicode_continue(&fuel)){ku_string_drop(&result);return (KuString){0};}
          uint32_t next=ku_unicode_read(s,&look);
          unsigned kind=ku_unicode_class(ku_unicode_context,sizeof(ku_unicode_context)/sizeof(*ku_unicode_context),next);
          if(kind==1u)continue;followed=kind==2u;break;
        }
        if(!followed){single=0x3c2u;mapped=&single;mapped_count=1u;}
      }
      for(size_t k=0;k<mapped_count;k++){
        if(!pass)length=ku_size_add(length,ku_unicode_width(mapped[k]),"Unicode string result");
        else ku_unicode_write(result.ptr,&out,mapped[k]);
      }
      unsigned kind=ku_unicode_class(ku_unicode_context,sizeof(ku_unicode_context)/sizeof(*ku_unicode_context),cp);
      if(kind!=1u)preceded=kind==2u;
    }
"#;
const CASE_END: &str = r#"  }
  return result;
}
static KuString ku_string_unicode_lower(KuString s){return ku_string_unicode_case(s,0);}
static KuString ku_string_unicode_upper(KuString s){return ku_string_unicode_case(s,1);}
"#;

#[cfg(test)]
mod tests {
    use super::{emit, COutput, CASE_TABLES, SPACE_TABLE};

    #[test]
    fn bootstrap_whitespace_matches_native_unicode_table() {
        let (major, minor, patch) = char::UNICODE_VERSION;
        let mut expected = COutput::new(1024);
        expected.push_str(&format!(
            "/* Rust Unicode whitespace {major}.{minor}.{patch}. Generated from char::is_whitespace(). */\n"
        ));
        expected.push_str(SPACE_TABLE);

        let actual = include_str!("../../bootstrap/tools/compiler_driver/string_trim_whitespace.h");
        assert_eq!(
            actual.replace("\r\n", "\n"),
            expected.finish().expect("whitespace table fits"),
            "regenerate the bootstrap whitespace table with the pinned Rust toolchain"
        );
    }

    #[test]
    fn unicode_fragments_are_lazy_and_respect_the_c_output_limit() {
        for (trim, casing) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut out = COutput::new(256 * 1024);
            emit(&mut out, trim, casing, false).unwrap();
            let text = out.finish().unwrap();
            assert_eq!(text.contains(SPACE_TABLE), trim);
            assert_eq!(text.contains(CASE_TABLES), casing);
            if !trim && !casing {
                assert!(text.is_empty());
            } else {
                let mut short = COutput::new(text.len() - 1);
                assert!(emit(&mut short, trim, casing, false).is_err());
                assert!(short.finish().is_err());
            }
        }
    }
}
