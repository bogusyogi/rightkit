//go:build darwin && !ios && (amd64 || arm64)

#include "textflag.h"

TEXT tramp_CFRelease<>(SB),NOSPLIT,$0-0
	JMP	rk_CFRelease(SB)
GLOBL	·addr_CFRelease(SB), RODATA, $8
DATA	·addr_CFRelease(SB)/8, $tramp_CFRelease<>(SB)

TEXT tramp_CFStringCreateWithCString<>(SB),NOSPLIT,$0-0
	JMP	rk_CFStringCreateWithCString(SB)
GLOBL	·addr_CFStringCreateWithCString(SB), RODATA, $8
DATA	·addr_CFStringCreateWithCString(SB)/8, $tramp_CFStringCreateWithCString<>(SB)

TEXT tramp_CFArrayGetCount<>(SB),NOSPLIT,$0-0
	JMP	rk_CFArrayGetCount(SB)
GLOBL	·addr_CFArrayGetCount(SB), RODATA, $8
DATA	·addr_CFArrayGetCount(SB)/8, $tramp_CFArrayGetCount<>(SB)

TEXT tramp_CFArrayGetValueAtIndex<>(SB),NOSPLIT,$0-0
	JMP	rk_CFArrayGetValueAtIndex(SB)
GLOBL	·addr_CFArrayGetValueAtIndex(SB), RODATA, $8
DATA	·addr_CFArrayGetValueAtIndex(SB)/8, $tramp_CFArrayGetValueAtIndex<>(SB)

TEXT tramp_CFDictionaryGetValue<>(SB),NOSPLIT,$0-0
	JMP	rk_CFDictionaryGetValue(SB)
GLOBL	·addr_CFDictionaryGetValue(SB), RODATA, $8
DATA	·addr_CFDictionaryGetValue(SB)/8, $tramp_CFDictionaryGetValue<>(SB)

TEXT tramp_CFNumberGetValue<>(SB),NOSPLIT,$0-0
	JMP	rk_CFNumberGetValue(SB)
GLOBL	·addr_CFNumberGetValue(SB), RODATA, $8
DATA	·addr_CFNumberGetValue(SB)/8, $tramp_CFNumberGetValue<>(SB)

TEXT tramp_CGEventCreateKeyboardEvent<>(SB),NOSPLIT,$0-0
	JMP	rk_CGEventCreateKeyboardEvent(SB)
GLOBL	·addr_CGEventCreateKeyboardEvent(SB), RODATA, $8
DATA	·addr_CGEventCreateKeyboardEvent(SB)/8, $tramp_CGEventCreateKeyboardEvent<>(SB)

TEXT tramp_CGEventSetFlags<>(SB),NOSPLIT,$0-0
	JMP	rk_CGEventSetFlags(SB)
GLOBL	·addr_CGEventSetFlags(SB), RODATA, $8
DATA	·addr_CGEventSetFlags(SB)/8, $tramp_CGEventSetFlags<>(SB)

TEXT tramp_CGEventPost<>(SB),NOSPLIT,$0-0
	JMP	rk_CGEventPost(SB)
GLOBL	·addr_CGEventPost(SB), RODATA, $8
DATA	·addr_CGEventPost(SB)/8, $tramp_CGEventPost<>(SB)

TEXT tramp_CGEventCreateMouseEvent<>(SB),NOSPLIT,$0-0
	JMP	rk_CGEventCreateMouseEvent(SB)
GLOBL	·addr_CGEventCreateMouseEvent(SB), RODATA, $8
DATA	·addr_CGEventCreateMouseEvent(SB)/8, $tramp_CGEventCreateMouseEvent<>(SB)

TEXT tramp_CGWarpMouseCursorPosition<>(SB),NOSPLIT,$0-0
	JMP	rk_CGWarpMouseCursorPosition(SB)
GLOBL	·addr_CGWarpMouseCursorPosition(SB), RODATA, $8
DATA	·addr_CGWarpMouseCursorPosition(SB)/8, $tramp_CGWarpMouseCursorPosition<>(SB)

TEXT tramp_CGWindowListCopyWindowInfo<>(SB),NOSPLIT,$0-0
	JMP	rk_CGWindowListCopyWindowInfo(SB)
GLOBL	·addr_CGWindowListCopyWindowInfo(SB), RODATA, $8
DATA	·addr_CGWindowListCopyWindowInfo(SB)/8, $tramp_CGWindowListCopyWindowInfo<>(SB)

TEXT tramp_CGPreflightScreenCaptureAccess<>(SB),NOSPLIT,$0-0
	JMP	rk_CGPreflightScreenCaptureAccess(SB)
GLOBL	·addr_CGPreflightScreenCaptureAccess(SB), RODATA, $8
DATA	·addr_CGPreflightScreenCaptureAccess(SB)/8, $tramp_CGPreflightScreenCaptureAccess<>(SB)

TEXT tramp_AXIsProcessTrusted<>(SB),NOSPLIT,$0-0
	JMP	rk_AXIsProcessTrusted(SB)
GLOBL	·addr_AXIsProcessTrusted(SB), RODATA, $8
DATA	·addr_AXIsProcessTrusted(SB)/8, $tramp_AXIsProcessTrusted<>(SB)

TEXT tramp_AXUIElementCreateApplication<>(SB),NOSPLIT,$0-0
	JMP	rk_AXUIElementCreateApplication(SB)
GLOBL	·addr_AXUIElementCreateApplication(SB), RODATA, $8
DATA	·addr_AXUIElementCreateApplication(SB)/8, $tramp_AXUIElementCreateApplication<>(SB)

TEXT tramp_AXUIElementSetAttributeValue<>(SB),NOSPLIT,$0-0
	JMP	rk_AXUIElementSetAttributeValue(SB)
GLOBL	·addr_AXUIElementSetAttributeValue(SB), RODATA, $8
DATA	·addr_AXUIElementSetAttributeValue(SB)/8, $tramp_AXUIElementSetAttributeValue<>(SB)

TEXT tramp_AudioObjectHasProperty<>(SB),NOSPLIT,$0-0
	JMP	rk_AudioObjectHasProperty(SB)
GLOBL	·addr_AudioObjectHasProperty(SB), RODATA, $8
DATA	·addr_AudioObjectHasProperty(SB)/8, $tramp_AudioObjectHasProperty<>(SB)

TEXT tramp_AudioObjectGetPropertyData<>(SB),NOSPLIT,$0-0
	JMP	rk_AudioObjectGetPropertyData(SB)
GLOBL	·addr_AudioObjectGetPropertyData(SB), RODATA, $8
DATA	·addr_AudioObjectGetPropertyData(SB)/8, $tramp_AudioObjectGetPropertyData<>(SB)

TEXT tramp_AudioObjectSetPropertyData<>(SB),NOSPLIT,$0-0
	JMP	rk_AudioObjectSetPropertyData(SB)
GLOBL	·addr_AudioObjectSetPropertyData(SB), RODATA, $8
DATA	·addr_AudioObjectSetPropertyData(SB)/8, $tramp_AudioObjectSetPropertyData<>(SB)

TEXT tramp_NSApplicationLoad<>(SB),NOSPLIT,$0-0
	JMP	rk_NSApplicationLoad(SB)
GLOBL	·addr_NSApplicationLoad(SB), RODATA, $8
DATA	·addr_NSApplicationLoad(SB)/8, $tramp_NSApplicationLoad<>(SB)

TEXT tramp_objc_getClass<>(SB),NOSPLIT,$0-0
	JMP	rk_objc_getClass(SB)
GLOBL	·addr_objc_getClass(SB), RODATA, $8
DATA	·addr_objc_getClass(SB)/8, $tramp_objc_getClass<>(SB)

TEXT tramp_sel_registerName<>(SB),NOSPLIT,$0-0
	JMP	rk_sel_registerName(SB)
GLOBL	·addr_sel_registerName(SB), RODATA, $8
DATA	·addr_sel_registerName(SB)/8, $tramp_sel_registerName<>(SB)

TEXT tramp_objc_msgSend<>(SB),NOSPLIT,$0-0
	JMP	rk_objc_msgSend(SB)
GLOBL	·addr_objc_msgSend(SB), RODATA, $8
DATA	·addr_objc_msgSend(SB)/8, $tramp_objc_msgSend<>(SB)

TEXT tramp_objc_autoreleasePoolPush<>(SB),NOSPLIT,$0-0
	JMP	rk_objc_autoreleasePoolPush(SB)
GLOBL	·addr_objc_autoreleasePoolPush(SB), RODATA, $8
DATA	·addr_objc_autoreleasePoolPush(SB)/8, $tramp_objc_autoreleasePoolPush<>(SB)

TEXT tramp_objc_autoreleasePoolPop<>(SB),NOSPLIT,$0-0
	JMP	rk_objc_autoreleasePoolPop(SB)
GLOBL	·addr_objc_autoreleasePoolPop(SB), RODATA, $8
DATA	·addr_objc_autoreleasePoolPop(SB)/8, $tramp_objc_autoreleasePoolPop<>(SB)
