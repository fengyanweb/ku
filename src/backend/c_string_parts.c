// Count once, then fill an exact array. Its elements outlive both inputs.
static void ku_string_part(KuArray_str *out, size_t index, KuString text, size_t start, size_t end) {
  if (start == end) {
    out->data[index] = ku_string_static((const uint8_t*)"", 0);
    return;
  }
  out->data[index] = ku_string_alloc(end - start);
  memcpy(out->data[index].ptr, text.ptr + start, end - start);
}

static KuArray_str ku_string_parts(KuString text, KuString sep, bool lines) {
  if (lines) sep = ku_string_static((const uint8_t*)"\n", 1);
  size_t total = 0, start = 0, at = 0;
  if (sep.len == 0) {
    total = ku_size_add(ku_string_char_len(text), 2, "string.split");
  } else {
    while (ku_bytes_find(text, sep, start, &at)) {
      ++total;
      start = at + sep.len;
    }
    if (!lines || start < text.len) total = ku_size_add(total, 1, "string.split");
  }
  KuArray_str result = {0};
  if (!total) return result;
  result.data = (KuString*)malloc(ku_size_mul(total, sizeof(KuString), "string.split"));
  if (!result.data) { fprintf(stderr, "string split allocation failed\n"); exit(1); }
  result.len = result.capacity = total;
  start = 0;
  size_t pos = 0;
  if (!sep.len) {
    ku_string_part(&result, pos++, text, 0, 0);
    while (start < text.len) {
      at = start + 1;
      while (at < text.len && (text.ptr[at] & 0xc0) == 0x80) ++at;
      ku_string_part(&result, pos++, text, start, at);
      start = at;
    }
  } else {
    while (ku_bytes_find(text, sep, start, &at)) {
      size_t end = at;
      if (lines && end > start && text.ptr[end - 1] == '\r') --end;
      ku_string_part(&result, pos++, text, start, end);
      start = at + sep.len;
    }
  }
  if (!lines || start < text.len) ku_string_part(&result, pos, text, start, text.len);
  return result;
}
