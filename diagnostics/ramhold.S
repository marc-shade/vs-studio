/* Early AUTO program for the bench 1040ST. READLOG observed $E0 at
   $00DC26 after writing zero. Keep its 4 KiB region in this process's
   TPA for one boot. Do not touch the suspect bytes or install a vector. */
        .equ page_start,0xd000
        .equ page_end,0xe000
        .text
        .globl _start
_start:
        movea.l 4(%sp),%a5
        lea     stack_top(%pc),%sp
        cmpa.l  (%a5),%a5               /* basepage agrees with p_lowtpa */
        bne.s   unavailable
        move.l  24(%a5),%d0             /* everything loaded through BSS */
        add.l   28(%a5),%d0
        cmpi.l  #page_start,%d0
        bhi.s   unavailable
        cmpi.l  #page_end,4(%a5)        /* exclusive p_hitpa */
        blo.s   unavailable
        lea     holding(%pc),%a0
        bsr.s   show
        move.l  #page_end,%d0
        sub.l   %a5,%d0                 /* Ptermres counts from the basepage */
        clr.w   -(%sp)
        move.l  %d0,-(%sp)
        move.w  #0x31,-(%sp)
        trap    #1
        addq.l  #8,%sp                  /* unexpected return */
unavailable:
        /* GEMDOS loaders can allocate the largest free block for a child.
           Give it back before GEM rebuilds the desktop on the failure path. */
        lea     stack_top(%pc),%a0
        suba.l  %a5,%a0
        move.l  %a0,-(%sp)
        move.l  %a5,-(%sp)
        clr.w   -(%sp)
        move.w  #0x4a,-(%sp)
        trap    #1
        lea     12(%sp),%sp
        lea     skipped(%pc),%a0
        bsr.s   show
        move.w  #1,-(%sp)
        move.w  #0x4c,-(%sp)
        trap    #1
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
        .asciz  "RAMHOLD: reserving through $00DFFF for this boot.\r\n"
skipped:
        .asciz  "RAMHOLD: cannot reserve $00D000-$00DFFF in this TPA.\r\n"
        .bss
        .balign 4
        .space 512
stack_top:
        .section .note.GNU-stack,"",@progbits
