/* Private comparison for the 1 MiB ST. Runs in user mode, before Studio
   touches MIDI or GEMCTL starts polling. All scratch space is in the
   current TPA. ACC has no initial stack. Keep A0 intact for its CRT. */
        .text
        .globl _start
_start:
        .if accessory
        movea.l %a0,%a5
        .else
        movea.l 4(%sp),%a5
        .endif
        lea     _start(%pc),%a4
        lea     256(%a5),%a3
        cmpa.l  %a3,%a4
        bne     bad_layout
        cmpa.l  (%a5),%a5
        bne     bad_layout
        cmpa.l  8(%a5),%a4
        bne     bad_layout
        cmpi.l  #payload-_start,12(%a5)
        bne     bad_layout
        lea     payload(%pc),%a1
        cmpa.l  16(%a5),%a1
        bne     bad_layout
        cmpi.l  #body_bytes,20(%a5)
        bne     bad_layout
        move.l  %a1,%d3
        addi.l  #body_bytes,%d3
        bcs     bad_layout
        cmp.l   24(%a5),%d3
        bne     bad_layout
        .if accessory
        /* The ACC is position independent. Its extended p_blen is
           accounted for by AES before any other application is loaded. */
        movea.l %a4,%a3
        adda.l  #acc_gap,%a3
        move.l  %d3,%d4
        add.l   28(%a5),%d4
        bcs     bad_layout
        cmp.l   4(%a5),%d4
        bhi     bad_layout
        .else
        /* Studio has ordinary absolute relocations. The builder already
           applied those relocations for this single target address. */
        movea.l #studio_target,%a3
        move.l  4(%a5),%d4
        subi.l  #8192,%d4
        bcs     bad_layout
        cmpa.l  %sp,%a3
        bhs     bad_layout
        .endif
        cmpa.l  %d3,%a3
        blo     bad_layout
        cmpa.l  #0x80000,%a3
        blo     bad_layout
        move.l  %a3,%d0
        btst    #0,%d0
        bne     bad_layout
        addi.l  #body_bytes+bss_bytes,%d0
        bcs     bad_layout
        cmpi.l  #0x100000,%d0
        bhi     bad_layout
        cmp.l   %d4,%d0
        bhi     bad_layout
        .if !accessory
        cmp.l   %sp,%d0
        bhs     bad_layout
        .endif
        movea.l %a3,%a2
        move.w  #body_bytes/2-1,%d0
copy_word:
        move.w  (%a1)+,(%a2)+
        dbra    %d0,copy_word
        move.w  #bss_bytes/2-1,%d0
clear_word:
        clr.w   (%a2)+
        dbra    %d0,clear_word

        /* CRC-32/ISO-HDLC over the bytes reread at the destination.
           The expected CRC comes from the host-side linked program. */
        movea.l %a3,%a2
        lea     crc_table(%pc),%a1
        moveq   #-1,%d1
        move.w  #body_bytes-1,%d0
crc_byte:
        moveq   #0,%d2
        move.b  (%a2)+,%d2
        eor.b   %d1,%d2
        lsl.w   #2,%d2
        lsr.l   #8,%d1
        move.l  (%a1,%d2.w),%d3
        eor.l   %d3,%d1
        dbra    %d0,crc_byte
        not.l   %d1
        cmpi.l  #body_crc,%d1
        bne     bad_crc
        move.w  #bss_bytes/2-1,%d0
check_zero:
        tst.w   (%a2)+
        bne     bad_zero
        dbra    %d0,check_zero
        .if accessory
        movea.l %a5,%a0
        .else
        /* Tell the original CRT how much it must keep when it calls
           Mshrink. Retain the original basepage, command line and stack. */
        move.l  %a3,%d0
        sub.l   %a4,%d0
        addi.l  #text_bytes,%d0
        move.l  %d0,12(%a5)
        add.l   %a4,%d0
        move.l  %d0,16(%a5)
        move.l  #body_bytes-text_bytes,20(%a5)
        addi.l  #body_bytes-text_bytes,%d0
        move.l  %d0,24(%a5)
        move.l  #bss_bytes,28(%a5)
        .endif
        jmp     (%a3)

bad_layout:
        lea     layout_label(%pc),%a1
        bra     refuse
bad_crc:
        lea     crc_label(%pc),%a1
        bra     refuse
bad_zero:
        lea     zero_label(%pc),%a1
refuse:
        .if accessory
        /* An ACC must keep yielding to AES even when it cannot start.
           Use only the independent storage in the prefix. No remote input. */
        lea     fail_stack_end(%pc),%sp
        move.l  %a1,-(%sp)
        lea     ctl_init(%pc),%a0
        bsr     call_aes
        lea     intin(%pc),%a0
        move.w  intout(%pc),(%a0)
        lea     addrin(%pc),%a0
        move.l  (%sp)+,(%a0)
        lea     ctl_menu(%pc),%a0
        bsr     call_aes
        lea     addrin(%pc),%a0
        lea     message(%pc),%a1
        move.l  %a1,(%a0)
idle:   lea     ctl_msg(%pc),%a0
        bsr     call_aes
        bra     idle
call_aes:
        lea     block(%pc),%a1
        move.l  %a1,%d1
        move.l  %a0,(%a1)+
        lea     global(%pc),%a0
        move.l  %a0,(%a1)+
        lea     intin(%pc),%a0
        move.l  %a0,(%a1)+
        lea     intout(%pc),%a0
        move.l  %a0,(%a1)+
        lea     addrin(%pc),%a0
        move.l  %a0,(%a1)+
        lea     addrout(%pc),%a0
        move.l  %a0,(%a1)+
        move.l  #200,%d0
        trap    #2
        rts
ctl_init: .word 10,0,1,0,0
ctl_menu: .word 35,1,1,1,0
ctl_msg:  .word 23,0,1,1,0
block:    .space 24
global:   .space 32
intin:    .space 32
intout:   .space 16
addrin:   .space 8
addrout:  .space 4
message:  .space 16
          .space 512
fail_stack_end:
layout_label: .asciz "  REMOTE: NO RAM"
crc_label:    .asciz "  REMOTE: CRC"
zero_label:   .asciz "  REMOTE: BSS"
        .else
        move.l  %a1,-(%sp)
        move.w  #9,-(%sp)
        trap    #1
        addq.l  #6,%sp
        move.w  #249,%d3
wait_vbl:
        move.w  #37,-(%sp)
        trap    #14
        addq.l  #2,%sp
        dbra    %d3,wait_vbl
        move.w  #1,-(%sp)
        move.w  #0x4c,-(%sp)
        trap    #1
layout_label: .asciz "\033EStudio stopped. Insufficient contiguous ST RAM or invalid basepage.\r\n"
crc_label:    .asciz "\033EStudio stopped. Loaded image failed its CRC check.\r\n"
zero_label:   .asciz "\033EStudio stopped. Upper RAM did not read back as zero.\r\n"
        .endif
        .balign 4
crc_table: .incbin "crc-table.bin"
payload:
