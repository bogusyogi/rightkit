#include "RightKitPillCABI.h"

static RightKitPillCallbackTable g_table;
static pthread_mutex_t g_table_lock = PTHREAD_MUTEX_INITIALIZER;

void rightkit_pill_callbacks_store(RightKitPillCallbackTable table) {
  pthread_mutex_lock(&g_table_lock);
  g_table = table;
  pthread_mutex_unlock(&g_table_lock);
}

RightKitPillCallbackTable rightkit_pill_callbacks_load(void) {
  pthread_mutex_lock(&g_table_lock);
  RightKitPillCallbackTable table = g_table;
  pthread_mutex_unlock(&g_table_lock);
  return table;
}
