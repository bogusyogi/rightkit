//go:build darwin && !ios && (amd64 || arm64)

package desktopinput

import (
	"errors"
	"runtime"
	"time"
	"unsafe"
)

// AppKit runs on the process's first thread only: the main goroutine stays on it.
func init() { runtime.LockOSThread() }

const (
	styleTitledClosable = 1 | 2
	floatingLevel       = 3
	sizableBoth         = 2 | 16
)

func class(name string) uintptr {
	bytes := append([]byte(name), 0)
	c := call(addr_objc_getClass, uintptr(unsafe.Pointer(&bytes[0])))
	runtime.KeepAlive(bytes)
	return c
}

func selector(name string) uintptr {
	bytes := append([]byte(name), 0)
	s := call(addr_sel_registerName, uintptr(unsafe.Pointer(&bytes[0])))
	runtime.KeepAlive(bytes)
	return s
}

// send is objc_msgSend with integer and object arguments. A buffer whose address is an argument is
// moved to the heap, so no stack growth on the way to the call can leave the address behind.
//
//go:uintptrescapes
func send(receiver uintptr, name string, args ...uintptr) uintptr {
	return call(addr_objc_msgSend, append([]uintptr{receiver, selector(name)}, args...)...)
}

func sendSize(receiver uintptr, name string, width, height float64) {
	size := &[2]float64{width, height}
	callFloats(addr_objc_msgSend, uintptr(unsafe.Pointer(size)), receiver, selector(name))
}

func nsString(text string) uintptr {
	bytes := append([]byte(text), 0)
	s := send(class("NSString"), "stringWithUTF8String:", uintptr(unsafe.Pointer(&bytes[0])))
	runtime.KeepAlive(bytes)
	return s
}

func goString(c uintptr) string {
	if c == 0 {
		return ""
	}
	start := *(*unsafe.Pointer)(unsafe.Pointer(&c))
	n := 0
	for *(*byte)(unsafe.Add(start, n)) != 0 {
		n++
	}
	return string(unsafe.Slice((*byte)(start), n))
}

func targetSupported() error { return nil }

// editMenu gives Command+V and its neighbours somewhere to go: without the menu a paste chord does
// nothing.
func editMenu(application uintptr) {
	item := func(title, action, key string) uintptr {
		var sel uintptr
		if action != "" {
			sel = selector(action)
		}
		return send(send(class("NSMenuItem"), "alloc"), "initWithTitle:action:keyEquivalent:", nsString(title), sel, nsString(key))
	}
	bar := send(class("NSMenu"), "new")
	send(bar, "addItem:", item("", "", ""))
	edit := send(send(class("NSMenu"), "alloc"), "initWithTitle:", nsString("Edit"))
	send(edit, "addItem:", item("Cut", "cut:", "x"))
	send(edit, "addItem:", item("Copy", "copy:", "c"))
	send(edit, "addItem:", item("Paste", "paste:", "v"))
	send(edit, "addItem:", item("Select All", "selectAll:", "a"))
	holder := item("Edit", "", "")
	send(holder, "setSubmenu:", edit)
	send(bar, "addItem:", holder)
	send(application, "setMainMenu:", bar)
}

// runPasteWindow creates the window and handles its events on the main thread.
func runPasteWindow(title string, requests <-chan request, reply func(response)) error {
	call(addr_NSApplicationLoad)
	pool := call(addr_objc_autoreleasePoolPush)
	application := send(class("NSApplication"), "sharedApplication")
	send(application, "setActivationPolicy:", 0)
	editMenu(application)
	send(application, "finishLaunching")

	window := send(send(class("NSWindow"), "alloc"), "init")
	box := send(send(class("NSTextView"), "alloc"), "init")
	if application == 0 || window == 0 || box == 0 {
		err := errors.New("the window cannot be created")
		reply(response{Error: err.Error()})
		return err
	}
	send(window, "setReleasedWhenClosed:", 0)
	send(window, "setStyleMask:", styleTitledClosable)
	send(window, "setTitle:", nsString(title))
	sendSize(window, "setContentSize:", 640, 220)
	sendSize(box, "setFrameSize:", 640, 220)
	send(box, "setAutoresizingMask:", sizableBoth)
	for _, name := range []string{"setRichText:", "setAutomaticQuoteSubstitutionEnabled:", "setAutomaticDashSubstitutionEnabled:",
		"setAutomaticTextReplacementEnabled:", "setAutomaticSpellingCorrectionEnabled:"} {
		send(box, name, 0)
	}
	send(window, "setContentView:", box)
	send(window, "center")
	send(window, "setLevel:", floatingLevel)

	mode := send(nsString("kCFRunLoopDefaultMode"), "retain")
	past := send(send(class("NSDate"), "distantPast"), "retain")
	call(addr_objc_autoreleasePoolPop, pool)

	pump := func() {
		pool := call(addr_objc_autoreleasePoolPush)
		defer call(addr_objc_autoreleasePoolPop, pool)
		for {
			event := send(application, "nextEventMatchingMask:untilDate:inMode:dequeue:", ^uintptr(0), past, mode, 1)
			if event == 0 {
				return
			}
			send(application, "sendEvent:", event)
		}
	}
	focused := func() bool {
		return send(application, "isActive")&0xff != 0 && send(window, "isKeyWindow")&0xff != 0 &&
			send(window, "firstResponder") == box
	}
	for i := 0; i < 20 && !focused(); i++ {
		send(application, "activateIgnoringOtherApps:", 1)
		send(window, "makeKeyAndOrderFront:", 0)
		send(window, "makeFirstResponder:", box)
		pump()
		time.Sleep(150 * time.Millisecond)
	}
	reply(response{Window: uint64(send(window, "windowNumber")), Focused: focused()})

	for {
		pump()
		if send(window, "isVisible")&0xff == 0 && send(application, "isHidden")&0xff == 0 {
			return errors.New("the window was closed")
		}
		select {
		case next := <-requests:
			pump()
			pool := call(addr_objc_autoreleasePoolPush)
			switch next.Op {
			case "text":
				text := goString(send(send(box, "string"), "UTF8String"))
				reply(response{Text: text, Focused: focused()})
			case "clear":
				send(box, "setString:", nsString(""))
				reply(response{Focused: focused()})
			case "focus":
				reply(response{Focused: focused()})
			default:
				reply(response{Error: "unknown request"})
			}
			call(addr_objc_autoreleasePoolPop, pool)
		case <-time.After(5 * time.Millisecond):
		}
	}
}
