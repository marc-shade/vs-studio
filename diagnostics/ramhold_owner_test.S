/* Hatari AUTO fixture for the TOS 1.00 PE_GO caller that frees its
   child's basepage after return. Use a real RAMHOLD.TOS as the child. */
        .text
        .globl _start
_start:
        movea.l 4(%sp),%a5
        lea     stack_top(%pc),%sp
        move.l  %sp,%d0
        sub.l   %a5,%d0
        move.l  %d0,-(%sp)
        move.l  %a5,-(%sp)
        clr.w   -(%sp)
        move.w  #0x4a,-(%sp)           /* Mshrink */
        trap    #1
        lea     12(%sp),%sp
        tst.l   %d0
        bne.s   fail
        clr.l   -(%sp)
        pea     tail(%pc)
        pea     child(%pc)
        move.w  #3,-(%sp)              /* Pexec, load only */
        move.w  #0x4b,-(%sp)
        trap    #1
        lea     16(%sp),%sp
        tst.l   %d0
        ble.s   fail
        movea.l %d0,%a4
        clr.l   -(%sp)
        move.l  %a4,-(%sp)
        clr.l   -(%sp)
        move.w  #4,-(%sp)              /* PE_GO */
        move.w  #0x4b,-(%sp)
        trap    #1
        lea     16(%sp),%sp
        tst.l   %d0
        bne.s   fail
        move.l  %a4,-(%sp)
        move.w  #0x49,-(%sp)           /* same cleanup as GEMDRIVE */
        trap    #1
        addq.l  #6,%sp
        tst.l   %d0
        bne.s   fail
        move.l  #0x8000,-(%sp)
        move.w  #0x48,-(%sp)
        trap    #1
        addq.l  #6,%sp
        tst.l   %d0
        ble.s   fail
        cmpi.l  #0xe000,%d0            /* this layout has no earlier 32 KiB hole */
        blo.s   fail
        clr.w   -(%sp)
        bra.s   terminate
fail:
        move.w  #1,-(%sp)
terminate:
        move.w  #0x4c,-(%sp)
        trap    #1
child:  .asciz  "A:\\RAMHOLD.TOS"
tail:   .byte   0,0
        .bss
        .balign 4
        .space  768
stack_top:
        .section .note.GNU-stack,"",@progbits
