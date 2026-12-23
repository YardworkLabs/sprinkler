	.syntax unified
	.arch armv6k
	.arm
	.text

	.macro merge_up low, high, shift
	mov	\low, \low, lsr #\shift
	orr	\low, \low, \high, lsl #(32 - \shift)
	.endm

	.macro merge_down high, low, shift
	mov	\high, \high, lsl #(32 - \shift)
	orr	\high, \high, \low, lsr #\shift
	.endm

	.macro forward_shifted shift
	subs	r2, r2, #32
	blo	2f
1:	pld	[r1, #64]
	mov	r3, lr
	ldmia	r1!, {r4-r10, lr}
	merge_up r3, r4, \shift
	merge_up r4, r5, \shift
	merge_up r5, r6, \shift
	merge_up r6, r7, \shift
	merge_up r7, r8, \shift
	merge_up r8, r9, \shift
	merge_up r9, r10, \shift
	merge_up r10, lr, \shift
	subs	r2, r2, #32
	stmia	r0!, {r3-r10}
	bhs	1b
2:	adds	r2, r2, #28
	bmi	4f
3:	mov	r3, lr
	ldr	lr, [r1], #4
	merge_up r3, lr, \shift
	subs	r2, r2, #4
	str	r3, [r0], #4
	bpl	3b
4:	add	r2, r2, #4
	sub	r1, r1, #(4 - \shift / 8)
	b	.Lforward_last_bytes
	.endm

	.macro backward_shifted shift
	subs	r2, r2, #32
	blo	2f
1:	pld	[r1, #-96]
	ldmdb	r1!, {r3-r10}
	merge_down lr, r10, \shift
	merge_down r10, r9, \shift
	merge_down r9, r8, \shift
	merge_down r8, r7, \shift
	merge_down r7, r6, \shift
	merge_down r6, r5, \shift
	merge_down r5, r4, \shift
	merge_down r4, r3, \shift
	subs	r2, r2, #32
	stmdb	r0!, {r4-r10, lr}
	mov	lr, r3
	bhs	1b
2:	adds	r2, r2, #28
	bmi	4f
3:	ldr	r3, [r1, #-4]!
	merge_down lr, r3, \shift
	subs	r2, r2, #4
	str	lr, [r0, #-4]!
	mov	lr, r3
	bpl	3b
4:	add	r2, r2, #4
	add	r1, r1, #(\shift / 8)
	b	.Lbackward_last_bytes
	.endm

	.macro entry names:vararg
	.irp	name, \names
	.global	\name
	.type	\name, %function
\name:
	.endr
	.endm

	.align	5
	entry	memmove, __aeabi_memmove, __aeabi_memmove4, __aeabi_memmove8
	sub	r3, r0, r1
	cmp	r3, r2
	blo	.Lbackward

	entry	memcpy, __aeabi_memcpy, __aeabi_memcpy4, __aeabi_memcpy8
	cmp	r2, #16
	blo	.Lforward_small
	push	{r0, r4-r10, lr}
	pld	[r1, #32]
	rsb	r3, r0, #0
	ands	r3, r3, #3
	beq	.Lforward_aligned
	sub	r2, r2, r3
	movs	r3, r3, lsl #31
	ldrbmi	r3, [r1], #1
	ldrbcs	r4, [r1], #1
	ldrbcs	r5, [r1], #1
	strbmi	r3, [r0], #1
	strbcs	r4, [r0], #1
	strbcs	r5, [r0], #1
.Lforward_aligned:
	ands	r3, r1, #3
	bne	.Lforward_shifted
	subs	r2, r2, #32
	blo	2f
1:	pld	[r1, #64]
	ldmia	r1!, {r3-r10}
	subs	r2, r2, #32
	stmia	r0!, {r3-r10}
	bhs	1b
2:	movs	r3, r2, lsl #28
	ldmiacs	r1!, {r3-r6}
	stmiacs	r0!, {r3-r6}
	ldmiami	r1!, {r3-r4}
	stmiami	r0!, {r3-r4}
	tst	r2, #4
	ldrne	r3, [r1], #4
	strne	r3, [r0], #4
	and	r2, r2, #3
.Lforward_last_bytes:
	movs	r2, r2, lsl #31
	ldrbcs	r3, [r1], #1
	ldrbcs	r4, [r1], #1
	ldrbmi	r5, [r1]
	strbcs	r3, [r0], #1
	strbcs	r4, [r0], #1
	strbmi	r5, [r0]
	pop	{r0, r4-r10, pc}

.Lforward_shifted:
	bic	r1, r1, #3
	cmp	r3, #2
	ldr	lr, [r1], #4
	beq	.Lforward_by_two
	bhi	.Lforward_by_three
	forward_shifted 8
.Lforward_by_two:
	forward_shifted 16
.Lforward_by_three:
	forward_shifted 24

.Lforward_small:
	orr	r3, r0, r1
	tst	r3, #3
	mov	ip, r0
	bne	2f
	subs	r2, r2, #4
	blo	3f
1:	ldr	r3, [r1], #4
	subs	r2, r2, #4
	str	r3, [ip], #4
	bhs	1b
3:	adds	r2, r2, #4
	bxeq	lr
2:	subs	r2, r2, #1
	bxlo	lr
4:	ldrb	r3, [r1], #1
	subs	r2, r2, #1
	strb	r3, [ip], #1
	bhs	4b
	bx	lr
	.size	memcpy, . - memcpy

.Lbackward:
	add	r0, r0, r2
	add	r1, r1, r2
	cmp	r2, #16
	blo	.Lbackward_small
	push	{r4-r10, lr}
	pld	[r1, #-32]
	ands	r3, r0, #3
	beq	.Lbackward_aligned
	sub	r2, r2, r3
	movs	r3, r3, lsl #31
	ldrbmi	r3, [r1, #-1]!
	ldrbcs	r4, [r1, #-1]!
	ldrbcs	r5, [r1, #-1]!
	strbmi	r3, [r0, #-1]!
	strbcs	r4, [r0, #-1]!
	strbcs	r5, [r0, #-1]!
.Lbackward_aligned:
	ands	r3, r1, #3
	bne	.Lbackward_shifted
	subs	r2, r2, #32
	blo	2f
1:	pld	[r1, #-96]
	ldmdb	r1!, {r3-r10}
	subs	r2, r2, #32
	stmdb	r0!, {r3-r10}
	bhs	1b
2:	movs	r3, r2, lsl #28
	ldmdbcs	r1!, {r3-r6}
	stmdbcs	r0!, {r3-r6}
	ldmdbmi	r1!, {r3-r4}
	stmdbmi	r0!, {r3-r4}
	tst	r2, #4
	ldrne	r3, [r1, #-4]!
	strne	r3, [r0, #-4]!
	and	r2, r2, #3
.Lbackward_last_bytes:
	movs	r2, r2, lsl #31
	ldrbcs	r3, [r1, #-1]!
	ldrbcs	r4, [r1, #-1]!
	ldrbmi	r5, [r1, #-1]
	strbcs	r3, [r0, #-1]!
	strbcs	r4, [r0, #-1]!
	strbmi	r5, [r0, #-1]!
	pop	{r4-r10, pc}

.Lbackward_shifted:
	bic	r1, r1, #3
	cmp	r3, #2
	ldr	lr, [r1]
	beq	.Lbackward_by_two
	bhi	.Lbackward_by_three
	backward_shifted 8
.Lbackward_by_two:
	backward_shifted 16
.Lbackward_by_three:
	backward_shifted 24

.Lbackward_small:
	subs	r2, r2, #1
	bxlo	lr
1:	ldrb	r3, [r1, #-1]!
	subs	r2, r2, #1
	strb	r3, [r0, #-1]!
	bhs	1b
	bx	lr
	.size	memmove, . - memmove

	.align	5
	entry	__aeabi_memclr, __aeabi_memclr4, __aeabi_memclr8
	mov	r2, #0

	entry	__aeabi_memset, __aeabi_memset4, __aeabi_memset8
	mov	r3, r1
	mov	r1, r2
	mov	r2, r3

	entry	memset
	mov	ip, r0
	cmp	r2, #8
	blo	.Lset_small
1:	tst	ip, #3
	strbne	r1, [ip], #1
	subne	r2, r2, #1
	bne	1b
	and	r1, r1, #255
	orr	r1, r1, r1, lsl #8
	orr	r1, r1, r1, lsl #16
	mov	r3, r1
	subs	r2, r2, #32
	blo	2f
	push	{r4-r8, lr}
	mov	r4, r1
	mov	r5, r1
	mov	r6, r1
	mov	r7, r1
	mov	r8, r1
	mov	lr, r1
1:	subs	r2, r2, #32
	stmia	ip!, {r1, r3-r8, lr}
	bhs	1b
	pop	{r4-r8, lr}
2:	tst	r2, #16
	stmiane	ip!, {r1, r3}
	stmiane	ip!, {r1, r3}
	tst	r2, #8
	stmiane	ip!, {r1, r3}
	tst	r2, #4
	strne	r1, [ip], #4
	tst	r2, #2
	strhne	r1, [ip], #2
	tst	r2, #1
	strbne	r1, [ip]
	bx	lr
.Lset_small:
	subs	r2, r2, #1
	bxlo	lr
	strb	r1, [ip], #1
	b	.Lset_small
	.size	memset, . - memset

	.section .note.GNU-stack, "", %progbits
