/* TOS AUTO program for test_dskbuf.py. The repository crt0 supplies main's
   user stack. Only the system variable lookup needs supervisor privilege. */
        .text
        .globl  main
main:
        pea     disk_buffer(%pc)
        move.w  #38,-(%sp)              /* XBIOS Supexec */
        trap    #14
        addq.l  #6,%sp
        movea.l %d0,%a4
        lea     report(%pc),%a5
        move.l  %d0,(%a5)+
        cmpi.l  #0x800,%d0              /* user-readable 1 MiB ST RAM */
        blo     publish
        cmpi.l  #0x100000-512,%d0
        bhi     publish
        btst    #0,%d0
        bne     publish

        pea     dta(%pc)
        move.w  #0x1a,-(%sp)            /* Fsetdta before the measured calls */
        trap    #1
        addq.l  #6,%sp

        lea     fixture(%pc),%a0
        bsr     open_readonly
        move.l  %d0,(%a5)+
        move.l  %d0,%d4
        bmi.s   open_failed
        move.l  %a4,-(%sp)
        move.l  #512,-(%sp)
        move.w  %d4,-(%sp)
        move.w  #0x3f,-(%sp)            /* Fread into the actual BIOS buffer */
        trap    #1
        lea     12(%sp),%sp
        bsr     snapshot
        move.w  %d4,-(%sp)
        move.w  #0x3e,-(%sp)
        trap    #1
        addq.l  #4,%sp
        bra.s   closed
open_failed:
        move.l  #SKIPPED,%d0            /* never pass an error as a handle */
        bsr     snapshot
        move.l  #SKIPPED,%d0
closed:
        bsr     snapshot
        lea     command(%pc),%a0
        bsr     open_readonly
        bsr     snapshot

        clr.w   -(%sp)
        pea     pattern(%pc)
        move.w  #0x4e,-(%sp)            /* Fsfirst */
        trap    #1
        addq.l  #8,%sp
        bsr     snapshot
        lea     dta(%pc),%a0
        moveq   #43,%d1
copy_dta:
        move.b  (%a0)+,(%a5)+
        dbra    %d1,copy_dta
        tst.l   %d0
        bne.s   no_search
        move.w  #0x4f,-(%sp)            /* Fsnext */
        trap    #1
        addq.l  #2,%sp
        bra.s   searched
no_search:
        move.l  #SKIPPED,%d0
searched:
        bsr     snapshot

        /* Independent write test. Create the handle first, then reseed the
           entire BIOS buffer. There is no OS call between seeding and Fwrite. */
        clr.l   -(%sp)
        pea     destination(%pc)
        bsr     gd_fcreate
        addq.l  #8,%sp
        move.l  %d0,(%a5)+
        move.l  %d0,%d4
        bmi.s   create_failed
        movea.l %a4,%a0
        moveq   #0,%d0
        move.w  #511,%d1
seed:
        move.b  %d0,(%a0)+
        addq.b  #1,%d0
        dbra    %d1,seed
        bsr     snapshot                /* verify the actual Fwrite input */
        move.l  %a4,-(%sp)
        move.l  #512,-(%sp)
        move.l  %d4,-(%sp)
        bsr     gd_fwrite
        lea     12(%sp),%sp
        bsr     snapshot                /* before Fclose can touch it */
        move.l  %d4,-(%sp)
        bsr     gd_fclose
        addq.l  #4,%sp
        bra.s   write_closed
create_failed:
        move.l  #SKIPPED,%d0
        bsr     snapshot
        bsr     snapshot
write_closed:
        move.l  %d0,(%a5)+
publish:
        /* The observer reads private RAM without issuing guest file calls.
           An invalid BIOS pointer is reported without dereferencing it. */
        lea     report(%pc),%a0
        move.l  #0x44534b42,%d6
        moveq   #0,%d0
        rts

disk_buffer:
        move.l  0x4c6.w,%d0
        rts
open_readonly:
        clr.w   -(%sp)
        move.l  %a0,-(%sp)
        move.w  #0x3d,-(%sp)
        trap    #1
        addq.l  #8,%sp
        rts
snapshot:
        move.l  %d0,(%a5)+
        movea.l %a4,%a0
        move.w  #512/4-1,%d1
copy_buffer:
        move.l  (%a0)+,(%a5)+
        dbra    %d1,copy_buffer
        rts

fixture:   .asciz "C:\\PROBE\\KNOWN.BIN"
command:   .asciz "C:\\REMOTE\\CMD.TXT"
pattern:   .asciz "C:\\PROBE\\*.BIN"
destination: .asciz "C:\\PROBE\\WRITTEN.OUT"
        .equ    SKIPPED,0x80000000
        .bss
        .balign 4
dta:    .space  44
report: .space  8+5*(4+512)+44+4+2*(4+512)+4
        .section .note.GNU-stack,"",@progbits
