//go:build windows && (amd64 || arm64)

package desktopinput

import (
	"context"
	"errors"
	"image"
	"image/png"
	"math"
	"os"
	"runtime"
	"syscall"
	"unsafe"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
)

var (
	gdi32                  = syscall.NewLazyDLL("gdi32.dll")
	procGetDC              = user32.NewProc("GetDC")
	procReleaseDC          = user32.NewProc("ReleaseDC")
	procMonitorFromRect    = user32.NewProc("MonitorFromRect")
	procGetMonitorInfoW    = user32.NewProc("GetMonitorInfoW")
	procSetThreadDpi       = user32.NewProc("SetThreadDpiAwarenessContext")
	procCreateCompatibleDC = gdi32.NewProc("CreateCompatibleDC")
	procDeleteDC           = gdi32.NewProc("DeleteDC")
	procCreateDIBSection   = gdi32.NewProc("CreateDIBSection")
	procSelectObject       = gdi32.NewProc("SelectObject")
	procDeleteObject       = gdi32.NewProc("DeleteObject")
	procBitBlt             = gdi32.NewProc("BitBlt")
	procGdiFlush           = gdi32.NewProc("GdiFlush")
)

const (
	dpiUnaware         = ^uintptr(0)             // (DPI_AWARENESS_CONTEXT)-1
	dpiPerMonitorV2    = ^uintptr(3)             // (DPI_AWARENESS_CONTEXT)-4
	copySourceLayered  = 0x00CC0020 | 0x40000000 // SRCCOPY | CAPTUREBLT
	monitorDefaultNull = 0
)

type monitorInfo struct {
	size          uint32
	monitor, work rect32
	flags         uint32
}

type bitmapHeader struct {
	size          uint32
	width, height int32
	planes, bits  uint16
	compression   uint32
	imageSize     uint32
	xPels, yPels  int32
	used, needed  uint32
}

var (
	_ [40]byte = [unsafe.Sizeof(monitorInfo{})]byte{}
	_ [40]byte = [unsafe.Sizeof(bitmapHeader{})]byte{}
)

func monitorArea(awareness, monitor uintptr) (rect32, error) {
	previous, _, _ := procSetThreadDpi.Call(awareness)
	if previous == 0 {
		return rect32{}, errors.New("desktopinput: the DPI awareness cannot be set")
	}
	defer procSetThreadDpi.Call(previous)
	info := monitorInfo{}
	info.size = uint32(unsafe.Sizeof(info))
	if ok, _, _ := procGetMonitorInfoW.Call(monitor, uintptr(unsafe.Pointer(&info))); ok == 0 {
		return rect32{}, errors.New("desktopinput: the monitor cannot be read")
	}
	return info.monitor, nil
}

// physicalRegion turns a region in the logical pixels this unaware process sees into screen pixels.
// The caller holds the OS thread.
func physicalRegion(region desktopcapture.Rect) (x, y, w, h int, err error) {
	logical := rect32{int32(math.Floor(region.X)), int32(math.Floor(region.Y)),
		int32(math.Ceil(region.X + region.W)), int32(math.Ceil(region.Y + region.H))}
	previous, _, _ := procSetThreadDpi.Call(dpiUnaware)
	monitor, _, _ := procMonitorFromRect.Call(uintptr(unsafe.Pointer(&logical)), monitorDefaultNull)
	procSetThreadDpi.Call(previous)
	if monitor == 0 {
		return 0, 0, 0, 0, errors.New("desktopinput: the region is on no monitor")
	}
	seen, err := monitorArea(dpiUnaware, monitor)
	if err != nil {
		return 0, 0, 0, 0, err
	}
	actual, err := monitorArea(dpiPerMonitorV2, monitor)
	if err != nil {
		return 0, 0, 0, 0, err
	}
	if logical.left < seen.left || logical.top < seen.top || logical.right > seen.right || logical.bottom > seen.bottom {
		return 0, 0, 0, 0, errors.New("desktopinput: the region does not lie on one monitor")
	}
	scale := float64(actual.right-actual.left) / float64(seen.right-seen.left)
	x = int(actual.left) + int(math.Round(float64(logical.left-seen.left)*scale))
	y = int(actual.top) + int(math.Round(float64(logical.top-seen.top)*scale))
	w = int(math.Round(float64(logical.right-logical.left) * scale))
	h = int(math.Round(float64(logical.bottom-logical.top) * scale))
	return x, y, w, h, nil
}

// capture copies screen pixels, layered windows included, into a new picture.
func capture(x, y, w, h int) (*image.NRGBA, error) {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	previous, _, _ := procSetThreadDpi.Call(dpiPerMonitorV2)
	if previous == 0 {
		return nil, errors.New("desktopinput: cannot read the screen in real pixels")
	}
	defer procSetThreadDpi.Call(previous)
	screen, _, _ := procGetDC.Call(0)
	if screen == 0 {
		return nil, errors.New("desktopinput: no screen context")
	}
	defer procReleaseDC.Call(0, screen)
	memory, _, _ := procCreateCompatibleDC.Call(screen)
	if memory == 0 {
		return nil, errors.New("desktopinput: no memory context")
	}
	defer procDeleteDC.Call(memory)
	header := bitmapHeader{width: int32(w), height: int32(-h), planes: 1, bits: 32}
	header.size = uint32(unsafe.Sizeof(header))
	var pixels unsafe.Pointer
	bitmap, _, _ := procCreateDIBSection.Call(screen, uintptr(unsafe.Pointer(&header)), 0, uintptr(unsafe.Pointer(&pixels)), 0, 0)
	if bitmap == 0 || pixels == nil {
		return nil, errors.New("desktopinput: no bitmap for the region")
	}
	defer procDeleteObject.Call(bitmap)
	old, _, _ := procSelectObject.Call(memory, bitmap)
	defer procSelectObject.Call(memory, old)
	if ok, _, err := procBitBlt.Call(memory, 0, 0, uintptr(w), uintptr(h), screen, uintptr(int32(x)), uintptr(int32(y)), copySourceLayered); ok == 0 {
		return nil, errors.Join(errors.New("desktopinput: the screen cannot be copied"), err)
	}
	procGdiFlush.Call()
	source := unsafe.Slice((*byte)(pixels), w*h*4)
	picture := image.NewNRGBA(image.Rect(0, 0, w, h))
	for i := 0; i < len(source); i += 4 {
		picture.Pix[i], picture.Pix[i+1], picture.Pix[i+2], picture.Pix[i+3] = source[i+2], source[i+1], source[i], 255
	}
	return picture, nil
}

func openGrabber(region desktopcapture.Rect) (func(context.Context, string) error, func(), error) {
	runtime.LockOSThread()
	x, y, w, h, err := physicalRegion(region)
	runtime.UnlockOSThread()
	if err != nil {
		return nil, nil, err
	}
	encoder := png.Encoder{CompressionLevel: png.BestSpeed}
	grab := func(_ context.Context, path string) error {
		picture, err := capture(x, y, w, h)
		if err != nil {
			return err
		}
		file, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, 0o600)
		if err != nil {
			return err
		}
		return errors.Join(encoder.Encode(file, picture), file.Close())
	}
	return grab, func() {}, nil
}
