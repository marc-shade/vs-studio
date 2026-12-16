; This opt-in comparison protects only the measured 68000 TOS 1.00
; user Fopen call. Never clear tracing globally, follow a saved PC, or
; repeat the Fopen when reporting a change. The private stack has the
; return address of this helper above the regular GEMDRIVE save area.
gd_guard_open:
    movea.l GD_CALLER_SP+4(sp),a1
    moveq #0,d7
    cmpi.w #$0300,4(a1)
    bne.s .snapshot
    cmpi.l #$00fc4cee,old_handler
    bne.s .snapshot
    bsr gd_aes_rom
    bne.s .snapshot
    move.l 6(a1),d7
    btst #0,d7
    bne.s .skip
    cmpi.l #$800,d7
    bcs.s .skip
    cmp.l $42e.w,d7
    bhs.s .skip
    cmpi.w #$0300,4(a1)
    beq.s .snapshot
.skip:
    moveq #0,d7
.snapshot:
    move.l a1,-(sp)
    move.l d7,-(sp)
    not.l d7
    move.l d7,-(sp)
    send_write_sync CMD_FOPEN_CALL,256
    move.l (sp)+,d7
    not.l d7
    movea.l (sp)+,a2
    movea.l (sp)+,a1
    tst.l d7
    beq.s .done
    cmpa.l d7,a2
    bne.s .done
    cmpa.l GD_CALLER_SP+4(sp),a1
    bne.s .done
    cmp.l 6(a1),d7
    bne.s .done
    cmpi.w #$8300,4(a1)
    bne.s .done
    ; The stacked PC, stack pointer and inverted copy agree. Require
    ; the same changed status again. An incoming trace stays untouched.
    cmpi.w #$8300,4(a1)
    bne.s .done
    move.w #$0300,4(a1)
    cmpi.w #$0300,4(a1)
    bne.s .done
    movem.l d0/d3-d6,-(sp)
    move.l #$47535231,d3             ; GSR1
    move.l d7,d4
    move.l #$8300003d,d5           ; observed status and Fopen
    move.l a1,d6
    addq.l #4,d6
    send_sync CMD_DEBUG,16
    movem.l (sp)+,d0/d3-d6
.done:
    tst.w d0
    rts
