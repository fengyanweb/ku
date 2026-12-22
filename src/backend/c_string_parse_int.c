static KuResult_int ku_string_parse_int(KuString text) {
  bool negative = text.len && text.ptr[0] == '-';
  size_t i = negative || (text.len && text.ptr[0] == '+');
  const uint64_t limit = (uint64_t)INT64_MAX + (negative ? 1u : 0u);
  uint64_t magnitude = 0;
  if (i == text.len) goto invalid;
  for (; i < text.len; ++i) {
    unsigned digit = (unsigned)text.ptr[i] - (unsigned)'0';
    if (digit > 9 || magnitude > (limit - digit) / 10) goto invalid;
    magnitude = magnitude * 10 + digit;
  }
  if (negative && magnitude == limit)
    return (KuResult_int){ .ok = true, .value = INT64_MIN };
  return (KuResult_int){ .ok = true, .value = negative ? -(int64_t)magnitude : (int64_t)magnitude };
invalid:
  return (KuResult_int){false, 0, ku_error_make(
      ku_string_static((const uint8_t*)"string", 6),
      ku_string_static((const uint8_t*)"invalid_integer", 15),
      ku_string_static((const uint8_t*)"expected a signed 64-bit decimal integer",
                       sizeof("expected a signed 64-bit decimal integer") - 1))};
}
