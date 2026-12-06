/* Verify returned Start/Continue, timing clocks, and Stop following targeted MMC. */
        .text
        .globl main
main:
        bsr     sample
        pea     play(%pc)
        bsr     send
        addq.l  #4,%sp
        bsr     sample
        moveq   #0,%d4
        btst    #0,4(%a3)
        bne     started
        bset    #0,%d4
started: cmpi.l #8,(%a3)
        bhs     clocked
        bset    #1,%d4
clocked:
        pea     stop(%pc)
        bsr     send
        addq.l  #4,%sp
        bsr     sample
        btst    #1,4(%a3)
        bne     stopped
        bset    #2,%d4
stopped: move.l %d4,%d0
finish: rts
send:   move.l  4(%sp),-(%sp)
        move.w  #5,-(%sp)
        move.w  #12,-(%sp)
        trap    #14
        addq.l  #8,%sp
        rts
sample: lea     clocks(%pc),%a3
        clr.l   (%a3)
        clr.b   4(%a3)
        moveq   #99,%d5
frame:  move.w  #37,-(%sp)
        trap    #14
        addq.l  #2,%sp
        moveq   #95,%d6
poll:   move.w  #3,-(%sp)
        move.w  #1,-(%sp)
        trap    #13
        addq.l  #4,%sp
        tst.l   %d0
        beq     next
        move.w  #3,-(%sp)
        move.w  #2,-(%sp)
        trap    #13
        addq.l  #4,%sp
        cmpi.b  #0xf8,%d0
        bne     transport
        addq.l  #1,(%a3)
        bra     other
transport: cmpi.b #0xfc,%d0
        bne     running
        bset    #1,4(%a3)
        bra     other
running: cmpi.b #0xfa,%d0
        beq     mark
        cmpi.b  #0xfb,%d0
        bne     other
mark:   bset    #0,4(%a3)
other:  dbra    %d6,poll
next:   dbra    %d5,frame
        rts
play:   .byte 0xf0,0x7f,0x10,6,3,0xf7
stop:   .byte 0xf0,0x7f,0x10,6,1,0xf7
clocks: .long 0
.byte 0
