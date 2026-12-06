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
