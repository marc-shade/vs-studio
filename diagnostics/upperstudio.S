/* Position-independent entry for the upper-RAM comparison copy. Preserve
   the original GEMDOS entry stack. The next entry is the normal Studio. */
        .text
        .globl _start
_start:
        lea     _start(%pc),%a4
        adda.l  #gap,%a4
        move.l  %a4,%d3
        lea     digits(%pc),%a0
        lea     address(%pc),%a1
        moveq   #7,%d2
1:      rol.l   #4,%d3
        moveq   #15,%d1
        and.l   %d3,%d1
        move.b  (%a0,%d1.w),(%a1)+
        dbra    %d2,1b
        pea     message(%pc)
        move.w  #9,-(%sp)
        trap    #1
        addq.l  #6,%sp
        moveq   #99,%d3
2:      move.w  #37,-(%sp)
        trap    #14
        addq.l  #2,%sp
        dbra    %d3,2b
        jmp     (%a4)
digits: .ascii "0123456789ABCDEF"
message: .ascii "\033EStudio upper RAM test. Program text at $"
address: .asciz "00000000\r\n"
