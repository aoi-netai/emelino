/* Queue and Semaphore own their storage on the fixed heap. The wait lines are
 * non-owning: a suspended frame holds its cell and any pending offer. */
typedef struct emela_sync_waiter emela_sync_waiter;
typedef struct { emela_sync_waiter *head, *tail; } emela_sync_line;
typedef void (*emela_queue_delivery)(void *, int, EmelaAny);
typedef struct {
  emela_sync_line waiting;
  int32_t permits, available;
} emela_semaphore;
typedef struct emela_queue_item {
  struct emela_queue_item *next;
  EmelaAny value;
} emela_queue_item;
typedef struct {
  emela_sync_line takers, offerers;
  emela_queue_item *head, *tail;
  int32_t capacity, size;
  int closed;
} emela_queue;
struct emela_sync_waiter {
  emela_frame base;
  emela_fiber *fiber;
  emela_sync_waiter *previous, *next;
  emela_sync_line *line;
  void *cell;
  void *result;
  emela_queue_delivery deliver;
  EmelaAny offered;
  int32_t permits;
};
_Static_assert(sizeof(emela_sync_waiter) <= EMELA_FRAME_BYTES, "increase frame_bytes for Queue or Semaphore");

/* The two numbers include the full Int range. Keep defect reporting independent
 * of stdio and of the configured capacity for program strings. */
static _Noreturn void emela_sync_defect(const char *message, int32_t n, int32_t limit) {
  char text[112], digits[10];
  uint16_t len = 0;
  for (; *message; message++) {
    if (*message != '%') { text[len++] = *message; continue; }
    if (n < 0) text[len++] = '-';
    uint32_t magnitude = n < 0 ? UINT32_C(0) - (uint32_t)n : (uint32_t)n;
    unsigned count = 0;
    do { digits[count++] = (char)('0' + magnitude % 10); magnitude /= 10; } while (magnitude);
    while (count) text[len++] = digits[--count];
    n = limit;
  }
  emela_board_defect(EMELA_DEFECT_PANIC, text, len);
}

static _Noreturn void emela_sync_blocked(void) {
  emela_board_defect(EMELA_DEFECT_PANIC, "immediate operation did not resume", UINT16_C(34));
}
static void emela_semaphore_serve(emela_semaphore *s);
static void emela_sync_remove(emela_sync_waiter *w) {
  if (w->previous != NULL) w->previous->next = w->next;
  else w->line->head = w->next;
  if (w->next != NULL) w->next->previous = w->previous;
  else w->line->tail = w->previous;
  w->line = NULL;
}
static void emela_sync_drop(emela_frame *frame) {
  emela_sync_waiter *w = (emela_sync_waiter *)frame;
  if (w->line != NULL) {
    emela_sync_remove(w);
    /* Cancelling the first permit request may free a smaller one behind it. */
    if (w->permits != 0) emela_semaphore_serve(w->cell);
  }
  emela_any_release(w->offered);
  emela_heap_release(w->cell);
}
static void emela_sync_step(emela_fiber *fiber, emela_frame *frame) {
  if (((emela_sync_waiter *)frame)->line != NULL) emela_scheduler_invalid();
  emela_frame_return(fiber);
}
static emela_sync_waiter *emela_sync_wait(emela_fiber *fiber, void *cell, emela_sync_line *line) {
  emela_sync_waiter *w = (emela_sync_waiter *)emela_frame_push(fiber, sizeof(*w), emela_sync_step);
  *w = (emela_sync_waiter){.base = w->base, .fiber = fiber, .line = line,
                           .cell = cell, .previous = line->tail};
  w->base.drop = emela_sync_drop;
  emela_heap_retain(cell);
  if (line->tail != NULL) line->tail->next = w;
  else line->head = w;
  line->tail = w;
  fiber->state = EMELA_FIBER_WAITING;
  emela_resume_boundary(fiber);
  return w;
}
static emela_sync_waiter *emela_sync_first(emela_sync_line *line) {
  /* The scheduler may still be unwinding another member of the same group. */
  while (line->head != NULL && emela_should_unwind(line->head->fiber))
    emela_sync_remove(line->head);
  return line->head;
}
static void emela_sync_serve(emela_sync_waiter *w) {
  emela_sync_remove(w);
  w->fiber->sync_served = 1;
  emela_ready_push(w->fiber);
}

static inline EMELA_UNUSED emela_semaphore *emela_semaphore_new(int32_t permits) {
  if (permits < 1) emela_sync_defect("semaphore needs at least 1 permit, but got %", permits, 0);
  emela_semaphore *s = emela_heap_allocate(sizeof(*s), EMELA_SEMAPHORE_KIND);
  *s = (emela_semaphore){.permits = permits, .available = permits};
  return s;
}
static void emela_semaphore_serve(emela_semaphore *s) {
  emela_sync_waiter *w;
  while ((w = emela_sync_first(&s->waiting)) != NULL && w->permits <= s->available) {
    s->available -= w->permits;
    emela_sync_serve(w);
  }
}
static int32_t emela_semaphore_claim(emela_semaphore *s, int32_t n, int wait) {
  if (n < 1) emela_sync_defect(wait ? "`Permits` needs at least 1 permit, but got %"
                                    : "`TryPermits` needs at least 1 permit, but got %", n, 0);
  if (n > s->permits) emela_sync_defect(wait ? "`Permits` asked for % permits of a semaphore with %"
                                              : "`TryPermits` asked for % permits of a semaphore with %", n, s->permits);
  emela_semaphore_serve(s);
  if (s->waiting.head != NULL || n > s->available) return 0;
  s->available -= n;
  return 1;
}
static inline EMELA_UNUSED void emela_semaphore_acquire(emela_fiber *fiber, emela_semaphore *s, int32_t n) {
  if (emela_semaphore_claim(s, n, 1)) return;
  if (fiber == NULL) emela_sync_blocked();
  emela_sync_wait(fiber, s, &s->waiting)->permits = n;
}
static inline EMELA_UNUSED int32_t emela_semaphore_try_acquire(emela_semaphore *s, int32_t n) {
  return emela_semaphore_claim(s, n, 0);
}
static inline EMELA_UNUSED void emela_semaphore_release(emela_semaphore *s, int32_t n) {
  if (n < 1 || n > s->permits - s->available) emela_scheduler_invalid();
  s->available += n;
  emela_semaphore_serve(s);
}

static inline EMELA_UNUSED emela_queue *emela_queue_new(int32_t capacity) {
  if (capacity < 1) emela_sync_defect("queue needs a capacity of at least 1, but got %", capacity, 0);
  emela_queue *q = emela_heap_allocate(sizeof(*q), EMELA_QUEUE_KIND);
  *q = (emela_queue){.capacity = capacity};
  return q;
}
static void emela_queue_deliver(void *out, emela_queue_delivery deliver, int found, EmelaAny item) {
  if (out != NULL) deliver(out, found, item);
  emela_any_release(item);
}
/* A queue only allocates nodes for values it actually buffers. A delivery to a
 * waiting reader never consumes capacity. item transfers its owned reference. */
static inline EMELA_UNUSED void emela_queue_offer(emela_fiber *fiber, emela_queue *q,
                                                 int32_t *out, EmelaAny item) {
  if (q->size == q->capacity) {
    if (fiber == NULL) emela_scheduler_invalid();
    emela_sync_waiter *w = emela_sync_wait(fiber, q, &q->offerers);
    w->result = out;
    w->offered = item;
    return;
  }
  emela_sync_waiter *w = emela_sync_first(&q->takers);
  if (w != NULL) {
    emela_queue_deliver(w->result, w->deliver, 1, item);
    emela_sync_serve(w);
  } else {
    emela_queue_item *node = emela_heap_allocate(sizeof(*node), EMELA_QUEUE_ITEM_KIND);
    *node = (emela_queue_item){.value = item};
    if (q->tail != NULL) q->tail->next = node;
    else q->head = node;
    q->tail = node;
    q->size++;
  }
  if (out != NULL) *out = 1;
}
static inline EMELA_UNUSED void emela_queue_take(emela_fiber *fiber, emela_queue *q,
                                                void *out, emela_queue_delivery deliver) {
  emela_queue_item *node = q->head;
  if (node == NULL) {
    if (q->closed || fiber == NULL) emela_queue_deliver(out, deliver, 0, (EmelaAny){0});
    else {
      emela_sync_waiter *w = emela_sync_wait(fiber, q, &q->takers);
      w->result = out;
      w->deliver = deliver;
    }
    return;
  }
  q->head = node->next;
  if (q->head == NULL) q->tail = NULL;
  EmelaAny item = node->value;
  node->next = NULL;
  emela_sync_waiter *w = emela_sync_first(&q->offerers);
  if (w != NULL) {
    /* Reuse the released slot without a transient extra allocation. */
    node->value = w->offered;
    w->offered = (EmelaAny){0};
    if (q->tail != NULL) q->tail->next = node;
    else q->head = node;
    q->tail = node;
    if (w->result != NULL) *(int32_t *)w->result = 1;
    emela_sync_serve(w);
  } else {
    q->size--;
    node->value = (EmelaAny){0};
    emela_heap_release(node);
  }
  emela_queue_deliver(out, deliver, 1, item);
}
static inline EMELA_UNUSED void emela_queue_close(emela_queue *q) {
  q->closed = 1;
  emela_sync_waiter *w;
  while ((w = emela_sync_first(&q->takers)) != NULL) {
    emela_queue_deliver(w->result, w->deliver, 0, (EmelaAny){0});
    emela_sync_serve(w);
  }
  while ((w = emela_sync_first(&q->offerers)) != NULL) {
    if (w->result != NULL) *(int32_t *)w->result = 0;
    emela_sync_serve(w);
  }
}
