#ifndef KU_BOOTSTRAP_CLOSED_TASKS_H
#define KU_BOOTSTRAP_CLOSED_TASKS_H

/* Standalone, single-owner continuations. Only for finite call trees with
 * immediate await, no handles, foreign waits, borrowed task parameters or
 * concurrent siblings. All leaves live in the root frame until retirement.
 * No stack pointers or owning payloads survive a yield. */
typedef enum {
    KU_CLOSED_PENDING, KU_CLOSED_READY, KU_CLOSED_CANCELLED,
    KU_CLOSED_EXPIRED, KU_CLOSED_EXHAUSTED, KU_CLOSED_RETIRED
} KuClosedStatus;

typedef struct {
    unsigned pc, depth, fuel;
    KuClosedStatus status;
    KuNum values[KU_CLOSED_SLOTS];
} KuClosedFrame;

static inline KuClosedStatus ku_closed_release(KuClosedFrame *f, KuClosedStatus reason) {
    f->pc = 0;
    f->depth = 0;
    f->fuel = 0;
    return f->status = reason;
}

static inline bool ku_closed_take(KuClosedFrame *f) {
    if (f->status != KU_CLOSED_READY || f->depth != 0) return false;
    ku_closed_release(f, KU_CLOSED_RETIRED);
    return true;
}

static inline KuClosedStatus ku_closed_yield(KuClosedFrame *f, unsigned next, bool entering) {
    if (entering) {
        if (f->depth >= 48) return ku_closed_release(f, KU_CLOSED_EXHAUSTED);
        f->depth++;
    } else {
        if (f->depth == 0) return ku_closed_release(f, KU_CLOSED_EXHAUSTED);
        f->depth--;
    }
    f->pc = next;
    return KU_CLOSED_PENDING;
}
#endif
