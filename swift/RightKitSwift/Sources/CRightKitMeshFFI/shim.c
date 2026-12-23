// SwiftPM needs one C source for a C target. The functions are in the host's static library (crate
// rightkit-mesh-ffi), which the host's targets link; nothing is defined here.
#include "rightkit_mesh_ffi.h"
