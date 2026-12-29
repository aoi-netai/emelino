/* SPDX-License-Identifier: Apache-2.0 */
#include "bsp.h"
#include "emela_board.h"
#include "emela_clock.h"
#include "pico/time.h"

/* The board has no calendar time to report as a Unix epoch. */
int64_t emela_board_clock_now(void) {
    emela_board_defect(EMELA_DEFECT_PANIC, "clock.now is not supported", 26);
}

#ifdef EMELA_HAS_TASK_RUNTIME
typedef struct {
    EmelaTask task;
    volatile bool used;
} SleepEntry;

static SleepEntry entries[PICO_TIME_DEFAULT_ALARM_POOL_MAX_TIMERS];

/* Runs in the timer ISR. */
static int64_t on_alarm(alarm_id_t id, void *user_data) {
    (void)id;
    SleepEntry *entry = user_data;
    EmelaTask task = entry->task;
    entry->used = false;
    emela_task_complete_unit(task);
    return 0;
}

void emela_board_clock_sleep(EmelaTask task, int32_t milliseconds) {
    for (int i = 0; i < PICO_TIME_DEFAULT_ALARM_POOL_MAX_TIMERS; i++) {
        SleepEntry *entry = &entries[i];
        if (entry->used) continue;
        entry->task = task;
        entry->used = true;
        if (add_alarm_in_ms((uint32_t)milliseconds, on_alarm, entry, true) >= 0) return;
        break;
    }
    emela_board_defect(EMELA_DEFECT_PANIC, "no free alarm", 13);
}
#endif
