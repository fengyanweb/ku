/* Byte counts are validated independently of the IR producer. Cursors are
 * offsets, never interior pointers. A false step yields to the Task driver. */
static bool ku_task_text_edges(KuString s, int64_t left, int64_t right) {
  if(left<0 || right<0 || (uint64_t)left>s.len || (uint64_t)right>s.len-(size_t)left)return false;
  return ((size_t)left==s.len || (s.ptr[left]&0xc0)!=0x80) &&
    (!right || (s.ptr[s.len-(size_t)right]&0xc0)!=0x80);
}
static bool ku_task_text_trim_step(KuString s,int64_t* left,int64_t* right) {
  size_t start=(size_t)*left,end=s.len-(size_t)*right;
  for(size_t fuel=512; fuel && start<end; --fuel) {
    size_t pos=start;
    uint32_t cp=ku_unicode_read(s,&pos);
    if(ku_unicode_class(ku_unicode_space,sizeof(ku_unicode_space)/sizeof(*ku_unicode_space),cp)){
      start=pos;
      *left=(int64_t)start;
      continue;
    }
    pos=end-1;
    while(pos>start && (s.ptr[pos]&0xc0)==0x80)--pos;
    size_t next=pos;
    cp=ku_unicode_read(s,&next);
    if(!ku_unicode_class(ku_unicode_space,sizeof(ku_unicode_space)/sizeof(*ku_unicode_space),cp))return true;
    end=pos;
    *right=(int64_t)(s.len-end);
  }
  return start==end;
}
