/* One Unicode scalar, not a byte offset or a borrowed slice. Bound the scan by
 * byte length even for a huge index. No index + 1 arithmetic on signed values. */
static KuString __ku_string_at(KuString text, int64_t index) {
  if (index>=0 && (uint64_t)index<text.len) {
    size_t start=0;
    while (start<text.len) {
      size_t end=start+1;
      while (end<text.len && (text.ptr[end]&0xc0)==0x80) ++end;
      if (index==0) {
        size_t size=end-start;
        uint8_t *owned=(uint8_t*)malloc(size);
        if (!owned) {
          static const uint8_t message[]="string allocation failed";
          __ku_sync_raise_http_json(message,sizeof(message)-1);
          return (KuString){0};
        }
        memcpy(owned,text.ptr+start,size);
        return (KuString){owned,size,size,KU_STRING_OWNED};
      }
      --index;
      start=end;
    }
  }
  static const uint8_t message[]="string index out of bounds";
  __ku_sync_raise_http_json(message,sizeof(message)-1);
  return (KuString){0};
}
