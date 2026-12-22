// Test TU only. Match pg19's pinned ABI header. No call to the example's
// code and no live socket, connection string, listener or database.
#define main ku_abi_oracle_main
#include <pg.c.c>
#undef main
#include <assert.h>
static uint32_t reply_case(KuTaskAdapterHostV1 *,KuTaskPgCapture,KuString,KuArray_str,KuResult_pg_result *);
#define ku_task_host_pg_query reply_case
#include "generated.inc"
#undef ku_task_host_pg_query

typedef struct {
    KuTaskDriverTicketV1 ticket;
    KuTaskControlV1 control;
    KuTaskBlockingTokenV1 token;
    KuStagePgBlock_392 f;
    KuStagePgBlock_529 g;
    unsigned mode;
    KuString *sent;
    unsigned reject,refuse_once,posted,taken,deletes,disposes;
} Rows;

static uint32_t recount(void *raw) {
    Rows *s=raw;
    size_t n=0;
    uint32_t status=ku_stage_pg_block_charge_392(&s->f,&n);
    if (!status) status=ku_stage_pg_block_charge_529(&s->g,&n);
    if (status!=KU_TASK_DRIVER_OK) return status;
    return ku_task_driver_reconcile_charge(&s->ticket,sizeof(*s),n);
}

// Only the successful transfer is simulated. Exercise the real host's
// refused queue path for a checked replacement failure. A submitted job
// borrows parameters until the exact ticket is physically retired.
static uint32_t reply_case(KuTaskAdapterHostV1 *h,KuTaskPgCapture c,KuString sql,
                          KuArray_str args,KuResult_pg_result *out) {
    Rows *s=h->allocation_context;
    assert(c.env==s && sql.len && args.len);
    uint32_t site=s->mode<6?s->f.rows.wait.site:s->g.rows.wait.site;
    assert(out==(s->mode<6?&s->f.rows.wait.incoming:&s->g.rows.wait.incoming));
    assert(args.len==(site==308?2u:1u));
    const char *p=site==472?"42":site==321?"11":s->mode==3?"x":"v";
    assert(args.data[0].len==strlen(p) && !memcmp(args.data[0].ptr,p,strlen(p)));
    if (args.len==2) assert(args.data[1].len==2 && !memcmp(args.data[1].ptr,"11",2));
    if (site==321 || site==472) assert(!memcmp(sql.ptr,"SELECT ",7));
    else assert(!memcmp(sql.ptr,"INSERT ",7));
    if (s->reject) {
        assert(!s->ticket.driver->blocking_pool && !s->sent);
        return ku_task_host_pg_query(h,c,sql,args,out);
    }
    if (!s->token.pool) {
        assert(!s->sent);
        s->sent=args.data;
        ++s->posted;
        s->token=(KuTaskBlockingTokenV1){s,6u,0,71u};
        return KU_TASK_CONTROL_PENDING;
    }
    assert(s->sent==args.data && s->token.pool==s && s->token.generation==71u);
    s->sent=NULL;
    s->token=(KuTaskBlockingTokenV1){0};
    size_t cost=sizeof(KuPgResult)+2u*sizeof(KuPgCell)+3u;
    assert(ku_task_driver_grow_charge(h->ticket,cost)==KU_TASK_DRIVER_OK);
    KuPgResult *r=ku_pg_result_new(2,2,3);
    assert(r && r->cells && r->bytes);
    r->rows=(site==308 && (s->mode==2 || s->mode==3)) || s->mode==7 ? 0 : 1; r->bytes_len=3;
    r->cells[0]=(KuPgCell){0,2}; r->cells[1]=(KuPgCell){2,1};
    memcpy(r->bytes,(s->mode==4 || s->mode==8)?"x2v":"42v",3u);
    *out=(KuResult_pg_result){true,r,{0}};
    return KU_TASK_CONTROL_OK;
}

static uint32_t resume_rows(void *raw) {
    Rows *s=raw;
    KuTaskAdapterHostV1 host={
        .ticket=&s->ticket,.control=&s->control,.minimum_charge=sizeof(*s),
        .allocation_host_bytes=sizeof(host),.allocation_host_abi=KU_TASK_ALLOCATION_HOST_ABI_VERSION,
        .allocation_context=s,.reconcile_charge=recount,.blocking=&s->token
    };
    KuTaskAdapterHostV1 *h=&host;
    static KuPgClient dormant;
    KuTaskPgCapture c={&dormant,s,ku_task_driver_now_ms()+3000u};
    for (unsigned m=0;m<9;m++) {
        s->mode=m;
        s->reject=(m==5);
        bool post=m<6;
        unsigned prev=s->posted, polls=0;
        if (post) {
            s->f=(KuStagePgBlock_392){0};
            s->f.v239=ku_string_static((const uint8_t*)(m==3?"x":"v"),1);
            if (m) assert(ku_task_driver_grow_charge(h->ticket,2u)==KU_TASK_DRIVER_OK);
            s->f.v242=m==0?ku_string_static((const uint8_t*)"",0):ku_string_from_int(11);
            s->f.v250=503;
            s->f.v252=ku_string_static((const uint8_t*)"failed",6);
        } else {
            s->g=(KuStagePgBlock_529){0};
            s->g.v419=42;
            s->g.v457=503;
            s->g.v459=ku_string_static((const uint8_t*)"failed",6);
        }
        assert(recount(s)==KU_TASK_DRIVER_OK);
        uint32_t *pc=post?&s->f.pc:&s->g.pc;
        for (unsigned step=0;*pc!=9002u && step<96;step++) {
            uint32_t after=post?ku_stage_pg_block_step_392(&s->f,h,c):ku_stage_pg_block_step_529(&s->g,h,c);
            if (after==KU_TASK_CONTROL_PENDING) {
                ++polls;
                assert(s->sent && s->token.pool==s && *pc>2048u && *pc<=4096u);
                KuTaskPgCapture other=c;
                other.deadline++;
                assert((post?ku_stage_pg_block_step_392(&s->f,h,other):ku_stage_pg_block_step_529(&s->g,h,other))==KU_TASK_CONTROL_INVALID_STATE);
                assert((post?ku_stage_pg_block_clear_392(&s->f,h,true):ku_stage_pg_block_clear_529(&s->g,h,true))==KU_TASK_CONTROL_PENDING);
            } else assert(after==KU_TASK_CONTROL_OK);
        }
        assert(*pc==9002u && !s->token.pool && !s->sent);
        assert(polls==s->posted-prev && polls==((m==2 || m==3)?2u:m==5?0u:1u));
        int64_t status=post?s->f.v250:s->g.v457;
        KuString body=post?s->f.v252:s->g.v459;
        const int expected[]={201,201,200,409,503,503,200,404,503};
        assert(status==expected[m]);
        const char *text=status==409?"{\"error\":\"request_id_conflict\"}":
            status==404?"{\"error\":\"not_found\"}":status==503?"failed":"{\"id\":42,\"title\":\"v\"}";
        assert(body.len==strlen(text) && !memcmp(body.ptr,text,body.len));
        assert((post?ku_stage_pg_block_step_392(&s->f,h,c):ku_stage_pg_block_step_529(&s->g,h,c))==KU_TASK_CONTROL_INVALID_STATE);
        assert((post?ku_stage_pg_block_clear_392(&s->f,h,true):ku_stage_pg_block_clear_529(&s->g,h,true))==KU_TASK_CONTROL_OK);
        assert(!s->f.rows.r310 && !s->f.rows.r283 && !s->g.rows.r474 && s->ticket.driver->reserved_bytes==sizeof(*s));
    }
    return KU_TASK_CONTROL_COMPLETED;
}

static uint32_t clean_rows(void *raw,uint32_t reason,KuTaskControlV1 *budget) {
    (void)raw; (void)reason; (void)budget; abort();
}
static void delete_rows(void *raw) {
    Rows *s=raw;
    assert(!s->deletes++ && !s->token.pool && !s->sent);
}
static void dispose_rows(KuTaskControlV1 *control,void *raw) {
    Rows *s=raw;
    assert(control==&s->control && !s->disposes++);
    assert(ku_task_driver_disposed(&s->ticket)==KU_TASK_DRIVER_OK);
}
static void abort_rows(void *raw) { (void)raw; abort(); }
static uint32_t take_rows(void *raw,void *out) {
    Rows *s=raw;
    assert(!s->taken++);
    *(unsigned*)out=s->posted;
    return KU_TASK_CONTROL_OK;
}
static void wake_rows(void *raw,size_t owner) { (void)raw; (void)owner; }
int main(void) {
    Rows s={0};
    KuTaskDriverV1 driver={0};
    KuTaskDriverSlotV1 slot={0};
    size_t ring=0;
    uint64_t deadline=ku_task_driver_now_ms()+5000u;
    size_t limit=ku_task_driver_fixed_storage_bytes(1)+sizeof(s)+8192u;
    assert(ku_task_driver_init_external(&driver,sizeof(driver),KU_TASK_DRIVER_ABI_VERSION,
        &slot,1,&ring,1,limit,1,deadline,&s,wake_rows)==KU_TASK_DRIVER_OK);
    assert(ku_task_driver_reserve(&driver,sizeof(s)+6u,&s.ticket)==KU_TASK_DRIVER_OK);
    KuTaskControlOwnerV1 owner={0};
    const KuTaskControlOpsV1 ops={resume_rows,clean_rows,delete_rows,abort_rows,take_rows,dispose_rows};
    assert(ku_task_control_init(&s.control,sizeof(s.control),KU_TASK_CONTROL_ABI_VERSION,&ops,&s,&owner)==KU_TASK_CONTROL_OK);
    assert(ku_task_driver_commit(&s.ticket,&owner,KU_TASK_DRIVER_START,deadline)==KU_TASK_DRIVER_OK);
    uint64_t next=0;
    assert(ku_task_driver_pump(&driver,0,1,&next)==KU_TASK_DRIVER_OK);
    unsigned n=0;
    assert(ku_task_driver_take_result(&s.ticket,&owner.lease,&n)==KU_TASK_CONTROL_OK && n==10);
    assert(ku_task_driver_take_result(&s.ticket,&owner.lease,&n)==KU_TASK_CONTROL_RESULT_TAKEN);
    assert(ku_task_driver_owner_drop(&s.ticket,&owner,deadline)==KU_TASK_DRIVER_OK);
    assert(ku_task_driver_pump(&driver,0,1,&next)==KU_TASK_DRIVER_OK);
    assert(s.taken==1 && s.deletes==1 && s.disposes==1 && !driver.reserved_bytes && !driver.resident && !driver.binding_count);
    assert(ku_task_driver_request_close(&driver,deadline)==KU_TASK_DRIVER_OK);
    assert(ku_task_driver_pump(&driver,0,1,&next)==KU_TASK_DRIVER_PENDING);
    assert(ku_task_driver_join(&driver,deadline)==KU_TASK_DRIVER_OK);
    assert(ku_task_driver_destroy(&driver)==KU_TASK_DRIVER_OK);
    return 0;
}
