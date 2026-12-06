/* Request device identity; a valid 15-byte Roland reply returns 32 + wire ID.
 * 1 means silence, 2 means bytes without a recognized identity. */
        .text
        .globl main
main:
        /* Make room for the reply when clocks have filled the TOS MIDI queue.
         * Limit the drain so a continuously transmitting device cannot stall us. */
        move.w  #1023,%d7
drain:  bsr     read_midi
        tst.w   %d0
        bmi     inquire
        dbra    %d7,drain
inquire:
        pea     request(%pc)
        move.w  #5,-(%sp)
        move.w  #12,-(%sp)
        trap    #14
        addq.l  #8,%sp
        moveq   #1,%d4
        moveq   #0,%d5
        move.w  #249,%d6
        lea     buffer(%pc),%a3
frame:  move.w  #37,-(%sp)
        trap    #14
        addq.l  #2,%sp
        moveq   #95,%d7
poll:   bsr     read_midi
        tst.w   %d0
        bmi     next
        moveq   #2,%d4
        cmpi.b  #0xf8,%d0
        bhs     more
        cmpi.b  #0xf0,%d0
        bne     append
        moveq   #0,%d5
append: cmpi.w  #15,%d5
        bhs     more
        move.b  %d0,(%a3,%d5.w)
        addq.w  #1,%d5
        cmpi.w  #15,%d5
        bne     more
        cmpi.w  #0xf07e,(%a3)
        bne     more
        cmpi.b  #6,3(%a3)
        bne     more
        cmpi.w  #0x0241,4(%a3)
        bne     more
        cmpi.b  #0xf7,14(%a3)
        bne     more
        moveq   #0,%d4
        move.b  2(%a3),%d4
        addi.w  #32,%d4
        bra     finish
more:   dbra    %d7,poll
next:   dbra    %d6,frame
finish: move.l  %d4,%d0
        rts
/* Return the next MIDI byte, or -1 if the BIOS input queue is empty. */
read_midi:
        move.w  #3,-(%sp)
        move.w  #1,-(%sp)
        trap    #13
        addq.l  #4,%sp
        tst.l   %d0
        beq     empty
        move.w  #3,-(%sp)
        move.w  #2,-(%sp)
        trap    #13
        addq.l  #4,%sp
        andi.l  #0xff,%d0
        rts
empty:  moveq   #-1,%d0
        rts
request: .byte 0xf0,0x7e,0x7f,6,1,0xf7
buffer:  .space 15
