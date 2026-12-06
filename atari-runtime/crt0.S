| crt0.S: start-up code, GEMDOS/XBIOS trap stubs and the libgcc helpers GCC
| emits for 32-bit multiply and divide, for a freestanding TOS program built
| with m68k-linux-gnu-gcc -m68000 -mpcrel (no libc, no relocations).
|
| Every C-visible stub takes 32-bit stack arguments only (declare them as
| long), so the layout is the same whatever GCC does with short promotion.
|
| Assembled with -DTRAPS_ONLY (aes.S includes it that way for REMOTE.ACC, which has its own start code in
| acc_crt0.S) it holds the stubs and helpers only: no _start, no _ssp_start, no stacks.

        .text
#ifndef TRAPS_ONLY
        .globl  _start
_start:
        move.l  4(%sp),%a5              | basepage
        | First of all, give this process a supervisor stack of its own. TOS 1.00 starts every program with
        | the supervisor stack at $4DB8, the top of the stack TOS's boot code runs on. A caller that started
        | us from there (a cartridge's init routine: the SidecarTridge DevOps runner) has its frames just
        | below, and our interrupts and system calls would overwrite them: the caller then resumes on garbage
        | when we return (bombs on the real 1040ST, 2026-11-23; test_stprobe_hatari.sh case tos100-cart,
        | test_sstack_hatari.sh for the other programs). TOS 1.04 does the same at $378A.
        | Super(0) enters supervisor mode on the user stack TOS gave us (the top of our own TPA); this first
        | trap is the only one that runs on the shared stack, and no program can avoid it.
        clr.l   -(%sp)
        move.w  #0x20,-(%sp)            | Super(0): d0 = the supervisor stack TOS gave us
        trap    #1
        addq.l  #6,%sp
        lea     _ssp_start(%pc),%a0
        move.l  %d0,(%a0)
        | Mshrink(0, basepage, size) while still on the TPA's top: the bss, and the two stacks in it, are
        | ours only once it worked. A failure ends the program with Mshrink's error code.
        move.l  #0x100,%d0
        add.l   12(%a5),%d0             | p_tlen
        add.l   20(%a5),%d0             | p_dlen
        add.l   28(%a5),%d0             | p_blen
        move.l  %d0,-(%sp)
        move.l  %a5,-(%sp)
        clr.w   -(%sp)
        move.w  #0x4a,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        tst.l   %d0
        bne.s   1f
        | The stacks lie past the program's bss, further than a 16-bit displacement reaches in a program with
        | large buffers (STWRITE), so their addresses are built from a 32-bit PC-relative offset.
        move.l  #_sstack_top-2f,%d1
2:      lea     2b(%pc),%a0
        add.l   %d1,%a0
        move.l  %a0,-(%sp)
        move.w  #0x20,-(%sp)            | Super(stack): user mode again, supervisor stack in our bss
        trap    #1
        addq.l  #6,%sp
        move.l  #_stack_top-3f,%d1
3:      lea     3b(%pc),%sp
        add.l   %d1,%sp                 | our user stack lives in bss too, inside the kept block
        lea     0x80(%a5),%a0           | command line: length byte then text
        move.l  %a0,-(%sp)
        bsr     main
        addq.l  #4,%sp
1:      move.w  %d0,-(%sp)
        move.w  #0x4c,-(%sp)            | Pterm(code): main's result, or Mshrink's error
        trap    #1
#endif

| ---- GEMDOS (trap #1) ----

        .globl  gd_cconws               | long gd_cconws(const char *s)
gd_cconws:
        move.l  4(%sp),-(%sp)
        move.w  #0x09,-(%sp)
        trap    #1
        addq.l  #6,%sp
        rts

        .globl  gd_cconis               | long gd_cconis(void): nonzero when a key waits
gd_cconis:
        move.w  #0x0b,-(%sp)
        trap    #1
        addq.l  #2,%sp
        rts

        .globl  gd_cnecin               | long gd_cnecin(void): read a key, no echo
gd_cnecin:
        move.w  #0x08,-(%sp)
        trap    #1
        addq.l  #2,%sp
        rts

        .globl  gd_fcreate              | long gd_fcreate(const char *name, long attr)
gd_fcreate:
        move.w  10(%sp),-(%sp)          | attr (low word)
        move.l  6(%sp),-(%sp)           | name
        move.w  #0x3c,-(%sp)
        trap    #1
        addq.l  #8,%sp
        rts

        .globl  gd_fwrite               | long gd_fwrite(long handle, long count, const void *buf)
gd_fwrite:
        move.l  12(%sp),-(%sp)          | buf
        move.l  12(%sp),-(%sp)          | count
        move.w  14(%sp),-(%sp)          | handle (low word)
        move.w  #0x40,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        rts

        .globl  gd_fclose               | long gd_fclose(long handle)
gd_fclose:
        move.w  6(%sp),-(%sp)
        move.w  #0x3e,-(%sp)
        trap    #1
        addq.l  #4,%sp
        rts

        .globl  gd_fdelete              | long gd_fdelete(const char *name)
gd_fdelete:
        move.l  4(%sp),-(%sp)
        move.w  #0x41,-(%sp)
        trap    #1
        addq.l  #6,%sp
        rts

        .globl  gd_frename              | long gd_frename(const char *old, const char *new): new must not exist
gd_frename:
        move.l  8(%sp),-(%sp)           | new
        move.l  8(%sp),-(%sp)           | old
        clr.w   -(%sp)                  | reserved
        move.w  #0x56,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        rts

        .globl  gd_fopen                | long gd_fopen(const char *name, long mode)
gd_fopen:
        move.w  10(%sp),-(%sp)          | mode (low word)
        move.l  6(%sp),-(%sp)           | name
        move.w  #0x3d,-(%sp)
        trap    #1
        addq.l  #8,%sp
        rts

        .globl  gd_fread                | long gd_fread(long handle, long count, void *buf)
gd_fread:
        move.l  12(%sp),-(%sp)          | buf
        move.l  12(%sp),-(%sp)          | count
        move.w  14(%sp),-(%sp)          | handle (low word)
        move.w  #0x3f,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        rts

        .globl  gd_fseek                | long gd_fseek(long offset, long handle, long mode): 0 start, 1 current, 2 end
gd_fseek:
        move.w  14(%sp),-(%sp)          | mode (low word)
        move.w  12(%sp),-(%sp)          | handle (low word)
        move.l  8(%sp),-(%sp)           | offset
        move.w  #0x42,-(%sp)
        trap    #1
        lea     10(%sp),%sp
        rts

        .globl  gd_dsetdrv              | long gd_dsetdrv(long drive)  0 = A:
gd_dsetdrv:
        move.w  6(%sp),-(%sp)
        move.w  #0x0e,-(%sp)
        trap    #1
        addq.l  #4,%sp
        rts

        .globl  gd_dsetpath             | long gd_dsetpath(const char *path)
gd_dsetpath:
        move.l  4(%sp),-(%sp)
        move.w  #0x3b,-(%sp)
        trap    #1
        addq.l  #6,%sp
        rts

        .globl  gd_pexec                | long gd_pexec(long mode, const char *name, const char *cmd, const char *env)
gd_pexec:
        move.l  16(%sp),-(%sp)          | env
        move.l  16(%sp),-(%sp)          | cmd
        move.l  16(%sp),-(%sp)          | name
        move.w  18(%sp),-(%sp)          | mode (low word)
        move.w  #0x4b,-(%sp)
        trap    #1
        lea     16(%sp),%sp
        rts

        .globl  gd_malloc               | long gd_malloc(long size): -1 = largest free block
gd_malloc:
        move.l  4(%sp),-(%sp)
        move.w  #0x48,-(%sp)
        trap    #1
        addq.l  #6,%sp
        rts

        .globl  gd_ptermres            | void gd_ptermres(long keep, long code)
gd_ptermres:
        move.w  10(%sp),-(%sp)          | code (low word)
        move.l  6(%sp),-(%sp)           | bytes to keep, from the basepage
        move.w  #0x31,-(%sp)
        trap    #1

| ---- XBIOS (trap #14) ----

        .globl  xb_floprd               | long xb_floprd(void *buf, long dev, long sect, long track, long side, long count)
xb_floprd:
        move.w  26(%sp),-(%sp)          | count
        move.w  24(%sp),-(%sp)          | side
        move.w  22(%sp),-(%sp)          | track
        move.w  20(%sp),-(%sp)          | sector
        move.w  18(%sp),-(%sp)          | device
        clr.l   -(%sp)                  | filler
        move.l  18(%sp),-(%sp)          | buffer
        move.w  #8,-(%sp)               | Floprd
        trap    #14
        lea     20(%sp),%sp
        rts

        .globl  xb_flopwr               | long xb_flopwr(void *buf, long dev, long sect, long track, long side, long count)
xb_flopwr:
        move.w  26(%sp),-(%sp)          | count
        move.w  24(%sp),-(%sp)          | side
        move.w  22(%sp),-(%sp)          | track
        move.w  20(%sp),-(%sp)          | sector
        move.w  18(%sp),-(%sp)          | device
        clr.l   -(%sp)                  | filler
        move.l  18(%sp),-(%sp)          | buffer
        move.w  #9,-(%sp)               | Flopwr
        trap    #14
        lea     20(%sp),%sp
        rts

        .globl  xb_flopfmt              | long xb_flopfmt(void *buf, long dev, long spt, long track, long side, long interleave, long virgin)
xb_flopfmt:
        move.w  30(%sp),-(%sp)          | virgin
        move.l  #0x87654321,-(%sp)      | magic
        move.w  32(%sp),-(%sp)          | interleave
        move.w  30(%sp),-(%sp)          | side
        move.w  28(%sp),-(%sp)          | track
        move.w  26(%sp),-(%sp)          | sectors per track
        move.w  24(%sp),-(%sp)          | device
        clr.l   -(%sp)                  | filler
        move.l  24(%sp),-(%sp)          | buffer
        move.w  #10,-(%sp)              | Flopfmt
        trap    #14
        lea     26(%sp),%sp
        rts

| ---- XBIOS Supexec: run a function in supervisor mode (needed to read $380) ----

        .globl  xb_supexec              | long xb_supexec(long (*fn)(void))
xb_supexec:
        move.l  4(%sp),-(%sp)
        move.w  #38,-(%sp)
        trap    #14
        addq.l  #6,%sp
        rts

| ---- Bus error test, supervisor mode only (call from a Supexec function) ----
| Reads addr (a word when word != 0, else a byte) with the bus error vector
| pointed at a local handler, interrupts masked. Returns 1 when the read
| completed, 0 when it bus-errored. Uses only d0/d1/a0/a1 (scratch).

        .globl  sv_readable             | long sv_readable(long addr, long word)
sv_readable:
        move.l  4(%sp),%a0
        move.l  8(%sp),%d0
        move.w  %sr,-(%sp)
        ori.w   #0x0700,%sr
        move.l  0x8.w,%d1               | save the bus error vector
        pea     9f(%pc)
        move.l  (%sp)+,0x8.w
        move.l  %sp,%a1                 | the handler unwinds to here
        tst.l   %d0
        beq.s   1f
        tst.w   (%a0)
        bra.s   2f
1:      tst.b   (%a0)
2:      moveq   #1,%d0
        bra.s   3f
9:      move.l  %a1,%sp                 | drop the bus error frame
        moveq   #0,%d0
3:      move.l  %d1,0x8.w
        move.w  (%sp)+,%sr
        rts

| ---- SidecarTridge debug window: a byte read at $FBFF00 + c emits c ----

        .globl  dbg_putc                | void dbg_putc(long c)
dbg_putc:
        move.l  4(%sp),%d0
        and.l   #0xff,%d0
        lea     0xfbff00,%a0
        tst.b   (%a0,%d0.l)
        rts

| ---- libgcc replacements (Fedora's cross gcc ships no libgcc) ----
| Calling convention: arguments on the stack, result in d0, d2-d7/a2-a6 preserved.

        .globl  __mulsi3                | long __mulsi3(long a, long b): low 32 bits of a*b
__mulsi3:
        move.l  4(%sp),%d0
        move.l  8(%sp),%d1
        movem.l %d2-%d3,-(%sp)
        move.l  %d0,%d2
        move.l  %d1,%d3
        swap    %d2
        swap    %d3
        mulu.w  %d1,%d2                 | a.hi * b.lo
        mulu.w  %d0,%d3                 | b.hi * a.lo
        add.w   %d3,%d2
        swap    %d2
        clr.w   %d2                     | cross terms << 16
        mulu.w  %d1,%d0                 | a.lo * b.lo
        add.l   %d2,%d0
        movem.l (%sp)+,%d2-%d3
        rts

| d0 = dividend, d1 = divisor  ->  d0 = quotient, d1 = remainder (unsigned)
udiv_core:
        movem.l %d2-%d3,-(%sp)
        move.l  %d1,%d2
        moveq   #0,%d1
        moveq   #31,%d3
1:      add.l   %d0,%d0                 | shift the dividend, top bit into X
        addx.l  %d1,%d1                 | remainder = remainder << 1 | that bit
        cmp.l   %d2,%d1
        bcs.s   2f
        sub.l   %d2,%d1
        addq.l  #1,%d0                  | quotient bit
2:      dbra    %d3,1b
        movem.l (%sp)+,%d2-%d3
        rts

        .globl  __udivsi3
__udivsi3:
        move.l  4(%sp),%d0
        move.l  8(%sp),%d1
        bsr     udiv_core
        rts

        .globl  __umodsi3
__umodsi3:
        move.l  4(%sp),%d0
        move.l  8(%sp),%d1
        bsr     udiv_core
        move.l  %d1,%d0
        rts

        .globl  __divsi3                | quotient takes the sign of a xor b
__divsi3:
        move.l  %d2,-(%sp)
        move.l  8(%sp),%d0
        move.l  12(%sp),%d1
        move.l  %d0,%d2
        eor.l   %d1,%d2
        tst.l   %d0
        bpl.s   1f
        neg.l   %d0
1:      tst.l   %d1
        bpl.s   2f
        neg.l   %d1
2:      bsr     udiv_core
        tst.l   %d2
        bpl.s   3f
        neg.l   %d0
3:      move.l  (%sp)+,%d2
        rts

        .globl  __modsi3                | remainder takes the sign of a
__modsi3:
        move.l  %d2,-(%sp)
        move.l  8(%sp),%d0
        move.l  12(%sp),%d1
        move.l  %d0,%d2
        tst.l   %d0
        bpl.s   1f
        neg.l   %d0
1:      tst.l   %d1
        bpl.s   2f
        neg.l   %d1
2:      bsr     udiv_core
        move.l  %d1,%d0
        tst.l   %d2
        bpl.s   3f
        neg.l   %d0
3:      move.l  (%sp)+,%d2
        rts

#ifndef TRAPS_ONLY
        .bss
        .balign 4
        .globl  _ssp_start              | long: the supervisor stack pointer this process was started with
_ssp_start:
        .space  4

| The stacks sit in a section of their own that stimage.ld places after every program's bss, so they do
| not push the program's own variables out of reach of its 16-bit PC-relative displacements. The
| supervisor stack comes first: STPROBE reads _sstack_top's address from C, 16 bits away.
        .section .stack,"aw",@nobits
        .balign 4
        .globl  _sstack_top             | the top of our own supervisor stack
_sstack:
        .space  4096
_sstack_top:
_stack: .space  8192
_stack_top:
#endif
