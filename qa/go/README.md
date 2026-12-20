# Go owner client for installed QA

This module lets Go journeys use the same background owner service as RightKit's Rust journeys. It contains the daemon client, the owner launch and observation APIs, and the reader for stored gate outputs. It uses the Go standard library.

Use the pinned `qa-owner-go` gate workspace for compilation and vetting. Gate does not launch an installed app. Run a consuming journey on its native host with the signed test program, snapshot configuration, installed binary and owner pass. A successful library build provides no evidence that a journey passed.

Use `owner.DefaultGuards()` with hidden launches. A failed snapshot, location or pass check stops the launch. On macOS, supply the executable path inside the bundle to the owner API. The owner launcher resolves its containing app and uses Launch Services. On Windows, supply the installed executable. Keep the foreground watch active through teardown and review the quit report before recording a pass.

On macOS the owner's private token file check reads ACLs through libc, so the module needs cgo (`CGO_ENABLED=1` with the Xcode command line tools). A macOS build without cgo compiles but refuses to read or write the token file.

Track shared QA migration in #2320. Existing journeys remain until the Go programs match their observed results on the same signed releases.
