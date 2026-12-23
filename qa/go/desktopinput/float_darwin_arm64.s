//go:build !ios

#include "textflag.h"

// R0 function, R1 pair, R2 to R5 integers
TEXT floatCall<>(SB),NOSPLIT|NOFRAME,$0-0
	MOVD	R0, R16
	FMOVD	0(R1), F0
	FMOVD	8(R1), F1
	MOVD	R2, R0
	MOVD	R3, R1
	MOVD	R4, R2
	MOVD	R5, R3
	JMP	(R16)

GLOBL	·floatCallAddr(SB), NOPTR, $8
DATA	·floatCallAddr(SB)/8, $floatCall<>(SB)
