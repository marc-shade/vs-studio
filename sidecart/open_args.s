; Fopen is selected before the driver chooses its arguments. An incorrect
; second S bit can leave A0 on the supervisor stack even for a user open.
; Run on GEMDRIVE's own stack, before the first filename load. On return
; Z means use A0. Otherwise D0 holds a GEMDOS error, with no disk command.
gd_open_args:
    tst.w _longframe.w
    bne.s .ok
    movea.l GD_CALLER_SP+4(sp),a1
    addq.l #4,a1
    move.w (a1),d5
    move.l usp,a2
    cmpa.l a1,a0
    beq.s .on_ssp
    ; The normal user path must agree with the independent USP.
    subq.l #6,a2
    cmpa.l a2,a0
    bne.s .inconsistent
    btst #13,d5
    bne.s .inconsistent
    bra.s .check
.on_ssp:
    btst #13,d5
    beq.s .inconsistent
.check:
    cmpi.w #$3d,6(a0)
    bne.s .inconsistent
.ok:
    moveq #0,d0
    rts

.inconsistent:
    ; The only correction allowed here is a read-only user Fopen on the
    ; measured TOS. Never choose a new stack on an ambiguous privileged
    ; call. Log the USP as a number even when it is unsafe to read.
    move.l 2(a1),d4
    swap d5
    move.w #$ffff,d5
    move.l usp,a2
    move.l a2,d6
    move.l #$47414531,d3             ; GAE1, declined
    cmpa.l a1,a0
    bne.s .note
    cmpi.l #$0300ffff,d5
    bne.s .note
    bsr gd_aes_rom
    bne.s .note
    cmpi.l #$00fc4cee,old_handler
    bne.s .note
    cmpi.l #$100000,$42e.w
    bne.s .note
    btst #0,d6
    bne.s .note
    cmpi.l #$800,d6
    bcs.s .note
    cmpi.l #$ffff8,d6
    bhi.s .note
    cmpi.w #$0300,(a1)
    bne.s .note
    cmpi.w #$3d,(a2)
    bne.s .note
    tst.w 6(a2)
    bne.s .note
    move.l 2(a2),d2
    cmpi.l #$800,d2
    bcs.s .note
    cmpi.l #$fff00,d2
    bhi.s .note
    move.w #$3d,d5
    move.l #$47415231,d3             ; GAR1, arguments selected from USP
.note:
    send_sync CMD_DEBUG,16
    bne.s .error
    cmpi.l #$47415231,d3
    bne.s .error
    ; A debug send may clobber A0-A3. Recheck before the real open.
    movea.l GD_CALLER_SP+4(sp),a1
    move.l usp,a0
    cmpa.l d6,a0
    bne.s .error
    cmp.l 6(a1),d4
    bne.s .error
    cmpi.w #$0300,4(a1)
    bne.s .error
    cmpi.w #$3d,(a0)
    bne.s .error
    cmp.l 2(a0),d2
    bne.s .error
    tst.w 6(a0)
    bne.s .error
    subq.l #6,a0
    moveq #0,d0
    rts
.error:
    moveq #GEMDOS_EIO,d0
    rts
