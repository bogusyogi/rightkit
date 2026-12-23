#include "textflag.h"

// R0 this, R1 function, R2 float bits, R3 GUID -> function(R0 this, R1 GUID, S0 float)
TEXT floatCall<>(SB),NOSPLIT|NOFRAME,$0-0
	MOVD	R1, R16
	FMOVS	R2, F0
	MOVD	R3, R1
	JMP	(R16)

GLOBL	·floatCallAddr(SB), NOPTR, $8
DATA	·floatCallAddr(SB)/8, $floatCall<>(SB)
