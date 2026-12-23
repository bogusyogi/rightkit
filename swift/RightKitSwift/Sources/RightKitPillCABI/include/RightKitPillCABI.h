// C adapter for a dictation pill hosted from another language: the callback table, its storage, and
// a macro that defines the exported entry points under symbol names the host chooses. Field order is
// part of the ABI: append only.
#ifndef RIGHTKIT_PILL_CABI_H
#define RIGHTKIT_PILL_CABI_H

#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>

typedef struct {
  int32_t (*copy_text)(const char *text);
  void (*update_history_item)(const char *delivery_id, const char *transcript);
  void (*open_hub)(int32_t tab);
  void (*dismiss_clipboard)(uint64_t generation);
  void (*dismiss_hint)(void);
  void (*set_screenshot_destination)(int32_t dest);
  void (*log)(const char *surface, const char *message);
  void (*stop_recording)(void);
  void (*cancel_processing)(void);
  void (*start_dictation)(void);
  void (*stop_and_send)(void);
  void (*request_clipboard_items)(void);
  void (*recover_terminal_error)(int64_t generation);
  int64_t (*terminal_error_generation)(void);
  int32_t (*splash_stalled)(int32_t waited_secs);
  void (*splash_action)(int32_t action);
  int32_t (*copy_last)(void);
  void (*splash_closed)(uint64_t generation);
} RightKitPillCallbackTable;

/// Replaces the stored table. Thread-safe.
void rightkit_pill_callbacks_store(RightKitPillCallbackTable table);
/// A copy of the stored table (all null before the first store). Thread-safe.
RightKitPillCallbackTable rightkit_pill_callbacks_load(void);

/// Defines the host-named exports. Use once, in one C file of the app.
/// PILL, SPLASH and HUB are the three symbol prefixes. INSTALL names an app function
/// `void INSTALL(void)` that installs the process host (`RightKitPillCABIHost.install`); it runs
/// once, before the first export that needs the host.
#define RIGHTKIT_PILL_DEFINE_C_ABI(PILL, SPLASH, HUB, INSTALL)                                        \
  void INSTALL(void);                                                                                 \
  void rightkit_pill_abi_init(void);                                                                  \
  void rightkit_pill_abi_shutdown(void);                                                              \
  void rightkit_pill_abi_refresh_action_sound_settings(void);                                         \
  void rightkit_pill_abi_push_event(int32_t kind, double level, bool cancellable, const char *label); \
  void rightkit_pill_abi_reveal(void);                                                                \
  void rightkit_pill_abi_set_visible(bool visible);                                                   \
  bool rightkit_pill_abi_is_visible(void);                                                            \
  bool rightkit_pill_abi_splash_handoff_active(void);                                                 \
  void rightkit_pill_abi_splash_handoff_force_complete(uint64_t generation);                          \
  void rightkit_pill_abi_set_clipboard_items(const char *json, int32_t mode, bool loaded, uint64_t generation); \
  void rightkit_pill_abi_close_clipboard(uint64_t generation);                                        \
  bool rightkit_pill_abi_clipboard_visible(void);                                                     \
  void rightkit_pill_abi_set_hint(int32_t view);                                                      \
  bool rightkit_pill_abi_splash_show(uint64_t generation);                                            \
  bool rightkit_pill_abi_splash_dismiss(uint64_t generation);                                         \
  void rightkit_pill_abi_splash_fly_into_pill(void);                                                  \
  void rightkit_pill_abi_hub_animate_from_pill(void *window);                                         \
  void rightkit_pill_abi_hub_animate_to_pill(void *window);                                           \
  static pthread_once_t rightkit_pill_abi_once = PTHREAD_ONCE_INIT;                                   \
  static void rightkit_pill_abi_ready(void) { pthread_once(&rightkit_pill_abi_once, INSTALL); }       \
  void PILL##_register_callbacks(RightKitPillCallbackTable table) { rightkit_pill_callbacks_store(table); } \
  void PILL##_init(void) { rightkit_pill_abi_ready(); rightkit_pill_abi_init(); }                     \
  void PILL##_shutdown(void) { rightkit_pill_abi_ready(); rightkit_pill_abi_shutdown(); }             \
  void PILL##_refresh_action_sound_settings(void) { rightkit_pill_abi_ready(); rightkit_pill_abi_refresh_action_sound_settings(); } \
  void PILL##_push_event(int32_t kind, double level, bool cancellable, const char *label) { rightkit_pill_abi_ready(); rightkit_pill_abi_push_event(kind, level, cancellable, label); } \
  void PILL##_reveal(void) { rightkit_pill_abi_ready(); rightkit_pill_abi_reveal(); }                 \
  void PILL##_set_visible(bool visible) { rightkit_pill_abi_ready(); rightkit_pill_abi_set_visible(visible); } \
  bool PILL##_is_visible(void) { rightkit_pill_abi_ready(); return rightkit_pill_abi_is_visible(); }  \
  bool PILL##_splash_handoff_active(void) { rightkit_pill_abi_ready(); return rightkit_pill_abi_splash_handoff_active(); } \
  void PILL##_splash_handoff_force_complete(uint64_t generation) { rightkit_pill_abi_ready(); rightkit_pill_abi_splash_handoff_force_complete(generation); } \
  void PILL##_set_clipboard_items(const char *json, int32_t mode, bool loaded, uint64_t generation) { rightkit_pill_abi_ready(); rightkit_pill_abi_set_clipboard_items(json, mode, loaded, generation); } \
  void PILL##_close_clipboard(uint64_t generation) { rightkit_pill_abi_ready(); rightkit_pill_abi_close_clipboard(generation); } \
  bool PILL##_clipboard_visible(void) { rightkit_pill_abi_ready(); return rightkit_pill_abi_clipboard_visible(); } \
  void PILL##_set_hint(int32_t view) { rightkit_pill_abi_ready(); rightkit_pill_abi_set_hint(view); }  \
  bool SPLASH##_show(uint64_t generation) { rightkit_pill_abi_ready(); return rightkit_pill_abi_splash_show(generation); } \
  bool SPLASH##_dismiss(uint64_t generation) { rightkit_pill_abi_ready(); return rightkit_pill_abi_splash_dismiss(generation); } \
  void SPLASH##_fly_into_pill(void) { rightkit_pill_abi_ready(); rightkit_pill_abi_splash_fly_into_pill(); } \
  void HUB##_animate_from_pill(void *window) { rightkit_pill_abi_ready(); rightkit_pill_abi_hub_animate_from_pill(window); } \
  void HUB##_animate_to_pill(void *window) { rightkit_pill_abi_ready(); rightkit_pill_abi_hub_animate_to_pill(window); }

#endif
