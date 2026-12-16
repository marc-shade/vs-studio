; Isolated 1 MiB comparison only. The system still owns the original
; screen at $f8000. Do not raise memtop or borrow application memory.
; No hook, no interrupt masking, and no write to the video registers.
gd_bank_screen:
    movem.l d0-d7/a0-a6,-(sp)
    bsr gd_aes_rom
    bne .done
    cmpi.l #$00fc4cee,$84.w
    bne .done
    cmpi.l #$20790000,$fca48e         ; VDI clears from v_bas_ad
    bne .done
    cmpi.l #$044e303c,$fca492
    bne .done
    cmpi.l #$1f3f7200,$fca496
    bne .done
    cmpi.l #$20c151c8,$fca49a
    bne .done
    cmpi.l #$fffc4e75,$fca49e
    bne .done
    cmpi.l #$100000,$42e.w           ; phystop
    bne .done
    cmpi.l #$f8000,memtop.w
    bne .done
    cmpi.l #$f8000,$44e.w
    bne .done
    xbios 4,2                        ; Getrez
    cmpi.w #1,d0
    bhi .done
    xbios 2,2                        ; Physbase
    cmpi.l #$f8000,d0
    bne .done

    ; Allocate a whole 32 KiB block to keep subsequent allocations at
    ; their original alignment. Reserve room to align the screen to 256.
    move.l #$8000,-(sp)
    gemdos Malloc,6
    tst.l d0
    ble.s .done
    cmp.l $432.w,d0                  ; membot
    bcs.s .done
    cmpi.l #$78000,d0
    bhi.s .release
    addi.l #255,d0
    andi.l #$ffffff00,d0
    move.l d0,a1
    movea.l #$f8000,a0
    move.w #7999,d1
.copy:
    move.l (a0)+,(a1)+
    dbf d1,.copy
    move.w #-1,-(sp)
    move.l d0,-(sp)
    move.l d0,-(sp)
    xbios 5,12                       ; Setscreen, keep current resolution
    bra.s .done
.release:
    ; Valid allocation but outside the low half. Keep the stock screen.
    move.l d0,-(sp)
    gemdos Mfree,6
.done:
    movem.l (sp)+,d0-d7/a0-a6
    rts
