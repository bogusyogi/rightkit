//go:build darwin && !ios && (amd64 || arm64)

package desktopinput

import (
	"syscall"
	_ "unsafe" // for go:linkname and go:cgo_import_dynamic
)

// The system libraries are bound without cgo, the way golang.org/x/sys/unix binds libSystem. Each
// address below is a trampoline in sym_darwin.s.

//go:linkname syscall_syscall6 syscall.syscall6
func syscall_syscall6(fn, a1, a2, a3, a4, a5, a6 uintptr) (r1, r2 uintptr, err syscall.Errno)

//go:cgo_import_dynamic rk_CFRelease CFRelease "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFRelease uintptr

//go:cgo_import_dynamic rk_CFStringCreateWithCString CFStringCreateWithCString "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFStringCreateWithCString uintptr

//go:cgo_import_dynamic rk_CFArrayGetCount CFArrayGetCount "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFArrayGetCount uintptr

//go:cgo_import_dynamic rk_CFArrayGetValueAtIndex CFArrayGetValueAtIndex "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFArrayGetValueAtIndex uintptr

//go:cgo_import_dynamic rk_CFDictionaryGetValue CFDictionaryGetValue "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFDictionaryGetValue uintptr

//go:cgo_import_dynamic rk_CFNumberGetValue CFNumberGetValue "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation"
var addr_CFNumberGetValue uintptr

//go:cgo_import_dynamic rk_CGEventCreateKeyboardEvent CGEventCreateKeyboardEvent "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGEventCreateKeyboardEvent uintptr

//go:cgo_import_dynamic rk_CGEventSetFlags CGEventSetFlags "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGEventSetFlags uintptr

//go:cgo_import_dynamic rk_CGEventPost CGEventPost "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGEventPost uintptr

//go:cgo_import_dynamic rk_CGEventCreateMouseEvent CGEventCreateMouseEvent "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGEventCreateMouseEvent uintptr

//go:cgo_import_dynamic rk_CGWarpMouseCursorPosition CGWarpMouseCursorPosition "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGWarpMouseCursorPosition uintptr

//go:cgo_import_dynamic rk_CGWindowListCopyWindowInfo CGWindowListCopyWindowInfo "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGWindowListCopyWindowInfo uintptr

//go:cgo_import_dynamic rk_CGPreflightScreenCaptureAccess CGPreflightScreenCaptureAccess "/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics"
var addr_CGPreflightScreenCaptureAccess uintptr

//go:cgo_import_dynamic rk_AXIsProcessTrusted AXIsProcessTrusted "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices"
var addr_AXIsProcessTrusted uintptr

//go:cgo_import_dynamic rk_AXUIElementCreateApplication AXUIElementCreateApplication "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices"
var addr_AXUIElementCreateApplication uintptr

//go:cgo_import_dynamic rk_AXUIElementSetAttributeValue AXUIElementSetAttributeValue "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/ApplicationServices"
var addr_AXUIElementSetAttributeValue uintptr

//go:cgo_import_dynamic rk_AudioObjectHasProperty AudioObjectHasProperty "/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio"
var addr_AudioObjectHasProperty uintptr

//go:cgo_import_dynamic rk_AudioObjectGetPropertyData AudioObjectGetPropertyData "/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio"
var addr_AudioObjectGetPropertyData uintptr

//go:cgo_import_dynamic rk_AudioObjectSetPropertyData AudioObjectSetPropertyData "/System/Library/Frameworks/CoreAudio.framework/Versions/A/CoreAudio"
var addr_AudioObjectSetPropertyData uintptr

//go:cgo_import_dynamic rk_NSApplicationLoad NSApplicationLoad "/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit"
var addr_NSApplicationLoad uintptr

//go:cgo_import_dynamic rk_objc_getClass objc_getClass "/usr/lib/libobjc.A.dylib"
var addr_objc_getClass uintptr

//go:cgo_import_dynamic rk_sel_registerName sel_registerName "/usr/lib/libobjc.A.dylib"
var addr_sel_registerName uintptr

//go:cgo_import_dynamic rk_objc_msgSend objc_msgSend "/usr/lib/libobjc.A.dylib"
var addr_objc_msgSend uintptr

//go:cgo_import_dynamic rk_objc_autoreleasePoolPush objc_autoreleasePoolPush "/usr/lib/libobjc.A.dylib"
var addr_objc_autoreleasePoolPush uintptr

//go:cgo_import_dynamic rk_objc_autoreleasePoolPop objc_autoreleasePoolPop "/usr/lib/libobjc.A.dylib"
var addr_objc_autoreleasePoolPop uintptr

// floatCallAddr is the trampoline of float_darwin_*.s: (function, *[2]float64, four integers) calls
// function with the integers as its integer arguments and the two numbers as its float arguments.
var floatCallAddr uintptr

// call calls a C function with up to six integer or pointer arguments.
//
//go:uintptrescapes
func call(fn uintptr, args ...uintptr) uintptr {
	var a [6]uintptr
	copy(a[:], args)
	r1, _, _ := syscall_syscall6(fn, a[0], a[1], a[2], a[3], a[4], a[5])
	return r1
}

// callFloats calls a C function that takes a pair of doubles (a point or a size).
//
//go:uintptrescapes
func callFloats(fn, pair uintptr, args ...uintptr) uintptr {
	var a [4]uintptr
	copy(a[:], args)
	r1, _, _ := syscall_syscall6(floatCallAddr, fn, pair, a[0], a[1], a[2], a[3])
	return r1
}
