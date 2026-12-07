/* Early AUTO program for the bench 1040ST. READLOG observed $E0 at
   $00DC26 after writing zero. Keep its 4 KiB region in this process's
   own allocation for one boot. GEMDRIVE on TOS 1.00 frees the child's
   basepage after PE_GO, including a basepage shortened by Ptermres. */
        .equ page_start,0xd000
        .equ page_end,0xe000
        .text
        .globl _start
_start:
        movea.l 4(%sp),%a5
        lea     stack_top(%pc),%sp
        cmpa.l  (%a5),%a5               /* basepage agrees with p_lowtpa */
        bne     unavailable
        move.l  24(%a5),%d0             /* everything loaded through BSS */
        add.l   28(%a5),%d0
        cmpi.l  #page_start,%d0
        bhi     unavailable
        cmpi.l  #page_end,4(%a5)        /* exclusive p_hitpa */
        blo     unavailable
        /* Return the heap to GEMDOS, then allocate the reservation with
           this process as its owner. Ptermres retains its owned blocks. */
        bsr     shrink_program
        tst.l   %d0
        bne     refused
        lea     stack_top(%pc),%a0
        move.l  #page_end,%d4
        sub.l   %a0,%d4
        move.l  %d4,-(%sp)
        move.w  #0x48,-(%sp)           /* Malloc */
        trap    #1
        addq.l  #6,%sp
        tst.l   %d0
        ble.s   refused
        move.l  %d0,%a4
        cmpi.l  #page_start,%d0
        bhi.s   wrong_block
        add.l   %d4,%d0
        cmpi.l  #page_end,%d0
        blo.s   wrong_block
        lea     holding(%pc),%a0
        bsr.s   show
        lea     stack_top(%pc),%a0
        move.l  %a0,%d0
        sub.l   %a5,%d0
        clr.w   -(%sp)
        move.l  %d0,-(%sp)
        move.w  #0x31,-(%sp)
        trap    #1
        addq.l  #8,%sp                  /* unexpected return */
wrong_block:
        move.l  %a4,-(%sp)
        move.w  #0x49,-(%sp)           /* Mfree only our own allocation */
        trap    #1
        addq.l  #6,%sp
        bra.s   refused
unavailable:
        bsr.s   shrink_program
refused:
        lea     skipped(%pc),%a0
        bsr.s   show
        move.w  #1,-(%sp)
        move.w  #0x4c,-(%sp)
        trap    #1
shrink_program:
        lea     stack_top(%pc),%a0
        suba.l  %a5,%a0
        move.l  %a0,-(%sp)
        move.l  %a5,-(%sp)
        clr.w   -(%sp)
        move.w  #0x4a,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        rts
show:
        move.l  %a0,-(%sp)
        move.w  #9,-(%sp)
        trap    #1
        addq.l  #6,%sp
        moveq   #99,%d3
1:      move.w  #37,-(%sp)              /* Vsync, allow the CRT to be read */
        trap    #14
        addq.l  #2,%sp
        dbra    %d3,1b
        rts
holding:
        .asciz  "RAMHOLD: reserving $D000-$DFFF (separate block).\r\n"
skipped:
        .asciz  "RAMHOLD: cannot reserve $00D000-$00DFFF in this TPA.\r\n"
        .bss
        .balign 4
        .space 512
stack_top:
        .section .note.GNU-stack,"",@progbits
