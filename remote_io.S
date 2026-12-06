        .text
        .globl midi_write
midi_write:
#ifdef MIX_TRACE
        move.l 8(%sp),-(%sp)
        move.l 8(%sp),-(%sp)
        jsr mixtrace_tx
        addq.l #8,%sp
#endif
        move.l  8(%sp),-(%sp)           /* buffer */
        move.w  10(%sp),-(%sp)          /* final byte index */
        move.w  #12,-(%sp)
        trap    #14
        addq.l  #8,%sp
        rts

        /* Standalone diagnostics use the runner ABI. Preserve C's registers. */
        .globl identify,check_transport
identify:
        movem.l %d3-%d7/%a3-%a6,-(%sp)
        bsr     identity_main
        movem.l (%sp)+,%d3-%d7/%a3-%a6
        rts
check_transport:
        movem.l %d3-%d7/%a3-%a6,-(%sp)
        bsr     check_main
        movem.l (%sp)+,%d3-%d7/%a3-%a6
        rts
#ifdef TEXT_REMOTE
#include "midi_input.inc"
#endif
        .section .note.GNU-stack,"",@progbits
