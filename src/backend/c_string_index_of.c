// Byte search on valid UTF-8 cannot start inside another scalar. Convert once.
static int64_t ku_string_index_of(KuString text, KuString needle) {
  size_t at = 0;
  if (!ku_bytes_find(text, needle, 0, &at)) return -1;
  return (int64_t)ku_string_char_len(ku_string_static(text.ptr, at));
}
