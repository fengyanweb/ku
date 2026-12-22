#include <locale.h>
#if defined(__APPLE__)
#include <xlocale.h>
#endif
static KuResult_float ku_string_parse_float(KuString text) {
  if (text.len > 0 && text.len <= 65536) {
    // strtod_l accepts hexadecimal input, infinities and whitespace. Restrict
    // its alphabet, then require conversion through the last byte.
    for (size_t i = 0; i < text.len; ++i) {
      unsigned char c = text.ptr[i];
      if (!(c >= '0' && c <= '9') && c != '.' && c != '+' && c != '-' && c != 'e' && c != 'E')
        goto invalid;
    }
    char small[96];
    char *buffer = text.len < sizeof small ? small : (char*)malloc(text.len + 1);
    if (!buffer) goto unavailable;
    memcpy(buffer, text.ptr, text.len);
    buffer[text.len] = 0;
    char *end = NULL;
#if defined(_WIN32)
    _locale_t locale = _create_locale(LC_NUMERIC, "C");
    if (!locale) { if (buffer != small) free(buffer); goto unavailable; }
    double n = _strtod_l(buffer, &end, locale);
    _free_locale(locale);
#else
    locale_t locale = newlocale(LC_NUMERIC_MASK, "C", (locale_t)0);
    if (!locale) { if (buffer != small) free(buffer); goto unavailable; }
    double n = strtod_l(buffer, &end, locale);
    freelocale(locale);
#endif
    bool ok = end == buffer + text.len && isfinite(n);
    if (buffer != small) free(buffer);
    if (ok) return (KuResult_float){.ok=true, .value=n};
  }
invalid:
  return (KuResult_float){false, 0.0, ku_error_make(
      ku_string_static((const uint8_t*)"string", 6),
      ku_string_static((const uint8_t*)"invalid_float", 13),
      ku_string_static((const uint8_t*)"expected a finite decimal float", sizeof("expected a finite decimal float")-1))};
unavailable:
  return (KuResult_float){false, 0.0, ku_error_make(
      ku_string_static((const uint8_t*)"string", 6),
      ku_string_static((const uint8_t*)"allocation_failed", 17),
      ku_string_static((const uint8_t*)"float conversion unavailable", sizeof("float conversion unavailable")-1))};
}
