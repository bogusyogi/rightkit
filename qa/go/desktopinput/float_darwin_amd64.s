//go:build !ios

#include "textflag.h"

// DI function, SI pair, DX CX R8 R9 integers
TEXT floatCall<>(SB),NOSPLIT|NOFRAME,$0-0
	MOVQ	DI, R11
	MOVSD	0(SI), X0
	MOVSD	8(SI), X1
	MOVQ	DX, DI
	MOVQ	CX, SI
	MOVQ	R8, DX
	MOVQ	R9, CX
	JMP	R11

GLOBL	·floatCallAddr(SB), NOPTR, $8
DATA	·floatCallAddr(SB)/8, $floatCall<>(SB)
