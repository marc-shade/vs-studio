#define AES_ONLY
#include "aes.S"
        .text
        .globl studio_font
studio_font:
        movem.l %d2/%a2,-(%sp)
        .word 0xa000
        move.l 4(%a1),%a0
        move.l 76(%a0),%a0
        move.l %a0,%d0
        movem.l (%sp)+,%d2/%a2
        rts
        .globl studio_present
studio_present:
        move.l 4(%sp),%a0
        move.l 8(%sp),%a1
        move.w #1999,%d0
1:      move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        move.l (%a1)+,(%a0)+
        dbra %d0,1b
        rts
        .globl joy_install,joy_remove,joy_take,joy_state
joy_install:
        bsr xb_kbdvbase
        move.l %d0,%a0
        lea previous_joy(%pc),%a1
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        move.l 24(%a0),(%a1)
        lea studio_joy(%pc),%a1
        move.l %a1,24(%a0)
        move.w (%sp)+,%sr
        rts
studio_joy:
        movem.l %d0/%a1,-(%sp)
        lea joy_state(%pc),%a1
        move.b (%a1),%d0
        not.b %d0
        and.b 2(%a0),%d0
        or.b %d0,1(%a1)
        move.b 2(%a0),(%a1)
        movem.l (%sp)+,%d0/%a1
        move.l previous_joy(%pc),-(%sp)
        rts
joy_take:
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        moveq #0,%d0
        lea joy_state(%pc),%a0
        move.b 1(%a0),%d0
        clr.b 1(%a0)
        move.w (%sp)+,%sr
        rts
joy_remove:
        bsr xb_kbdvbase
        move.l %d0,%a0
        lea studio_joy(%pc),%a1
        move.w %sr,-(%sp)
        ori.w #0x0700,%sr
        cmpa.l 24(%a0),%a1
        bne 1f
        move.l previous_joy(%pc),24(%a0)
1:      move.w (%sp)+,%sr
        rts
        .bss
        .even
previous_joy: .space 4
joy_state: .space 2
        .text
        .globl memcpy
memcpy:
        move.l 4(%sp),%a0
        move.l 8(%sp),%a1
        move.l 12(%sp),%d1
        beq 2f
1:      move.b (%a1)+,(%a0)+
        subq.l #1,%d1
        bne 1b
2:      move.l 4(%sp),%d0
        move.l %d0,%a0
        rts
        .globl studio_exit
studio_exit:
        ctl 19,0,1,0,0
        bra aes_trap
        .globl studio_mouse
studio_mouse:
        ctl 78,1,1,1,0
        lea aes_intin(%pc),%a0
        move.w 6(%sp),(%a0)
        lea aes_addrin(%pc),%a0
        clr.l (%a0)
        bra aes_trap
        .globl studio_vdi
studio_vdi:
        move.l 4(%sp),%d1
        moveq #115,%d0
        trap #2
        rts
        .globl studio_tick
studio_tick:
        move.l 0x4ba.w,%d0
        rts
        .globl studio_midi_read
studio_midi_read:
        move.w #3,-(%sp)
        move.w #1,-(%sp)
        trap #13
        addq.l #4,%sp
        tst.l %d0
        beq 1f
        move.w #3,-(%sp)
        move.w #2,-(%sp)
        trap #13
        addq.l #4,%sp
        andi.l #255,%d0
        rts
1:      moveq #-1,%d0
        rts
        .section .note.GNU-stack,"",@progbits


        .text
        .globl memset
memset:
        move.l  4(%sp),%a0
        move.l  8(%sp),%d0
        move.l  12(%sp),%d1
        beq.s   2f
1:      move.b  %d0,(%a0)+
        subq.l  #1,%d1
        bne.s   1b
2:      move.l  4(%sp),%a0
        move.l  %a0,%d0
        rts
