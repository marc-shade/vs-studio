| aes.S: the AES calls, and the XBIOS/BIOS stubs beyond crt0.S's, that REMOTE.ACC (remote.c) uses; it also brings
| in crt0.S's GEMDOS/XBIOS stubs and libgcc helpers (assembled with TRAPS_ONLY, so without crt0.S's start code).
|
| Every C-visible function takes 32-bit stack arguments only (declare them as long or as pointers), like crt0.S's.
| The AES is trap #2 with d0 = $C8 and d1 = the address of the parameter block, six pointers to the control,
| global, int_in, int_out, addr_in and addr_out arrays (Digital Research AES guide). The block is filled with
| PC-relative addresses on every call, since a position-independent program holds no absolute address.
| d0-d2/a0-a2 are scratch across every function here (build.sh compiles C with TRAP_SAFE).
|
| KEYTEST.PRG (keytest.c, a Hatari test program) links this file through keytest_sys.S with AES_ONLY defined: it has
| crt0.S's start code and stubs already, so crt0.S is not included a second time.
|
| Gaps / not covered: one parameter block, so the functions are not reentrant (an accessory is one thread);
| evnt_multi waits for the timer and messages only (every mouse and button field is 0; evnt_button_key has them);
| no AES call checks the application id that appl_init returned.

#ifndef AES_ONLY
#define TRAPS_ONLY
#include "crt0.S"
#endif

        .text

| control[] = { opcode, int_in count, int_out count, addr_in count, addr_out count }
        .macro  ctl op, ni, no, nai, nao
        lea     aes_control(%pc),%a0
        move.w  #\op,(%a0)+
        move.w  #\ni,(%a0)+
        move.w  #\no,(%a0)+
        move.w  #\nai,(%a0)+
        move.w  #\nao,(%a0)
        .endm

| the AES call itself, control[] already set: -> d0 = int_out[0], sign-extended
aes_trap:
        lea     aes_pb(%pc),%a0
        lea     aes_control(%pc),%a1
        move.l  %a1,(%a0)+
        lea     aes_global(%pc),%a1
        move.l  %a1,(%a0)+
        lea     aes_intin(%pc),%a1
        move.l  %a1,(%a0)+
        lea     aes_intout(%pc),%a1
        move.l  %a1,(%a0)+
        lea     aes_addrin(%pc),%a1
        move.l  %a1,(%a0)+
        lea     aes_addrout(%pc),%a1
        move.l  %a1,(%a0)
        lea     aes_pb(%pc),%a0
        move.l  %a0,%d1
        move.l  #0xc8,%d0
        trap    #2
        move.w  aes_intout(%pc),%d0
        ext.l   %d0
        rts

        .globl  appl_init               | long appl_init(void): the application id, -1 on failure
appl_init:
        ctl     10, 0, 1, 0, 0
        bra     aes_trap

        .globl  menu_register           | long menu_register(long apid, const char *title): the Desk menu slot 0-5, -1 none
menu_register:
        ctl     35, 1, 1, 1, 0
        lea     aes_intin(%pc),%a0
        move.w  6(%sp),(%a0)            | apid (low word)
        lea     aes_addrin(%pc),%a0
        move.l  8(%sp),(%a0)            | title
        bra     aes_trap

        .globl  evnt_multi              | long evnt_multi(long flags, long ms, short msg[8]): the events that happened
evnt_multi:
        ctl     25, 16, 7, 1, 0
        lea     aes_intin(%pc),%a0
        moveq   #15,%d0
1:      clr.w   (%a0)+                  | every button, rectangle and count field 0
        dbra    %d0,1b
        lea     aes_intin(%pc),%a0
        move.w  6(%sp),(%a0)            | ev_mflags
        move.w  10(%sp),28(%a0)         | ev_mtlocount: the delay's low word
        move.w  8(%sp),30(%a0)          | ev_mthicount: its high word
        lea     aes_addrin(%pc),%a0
        move.l  12(%sp),(%a0)           | ev_mmgpbuff
        bra     aes_trap

        .globl  evnt_button_key         | long evnt_button_key(long flags, long clicks, long mask, long state, long ms,
evnt_button_key:                        |                      short out[6]): evnt_multi with the button fields set;
        ctl     25, 16, 7, 1, 0         | out = mouse x, y, buttons, shift keys, key word, clicks
        lea     aes_intin(%pc),%a0
        moveq   #15,%d0
1:      clr.w   (%a0)+                  | both mouse rectangles 0
        dbra    %d0,1b
        lea     aes_intin(%pc),%a0
        move.w  6(%sp),(%a0)            | ev_mflags
        move.w  10(%sp),2(%a0)          | ev_mbclicks
        move.w  14(%sp),4(%a0)          | ev_mbmask
        move.w  18(%sp),6(%a0)          | ev_mbstate
        move.w  22(%sp),28(%a0)         | ev_mtlocount
        move.w  20(%sp),30(%a0)         | ev_mthicount
        lea     aes_addrin(%pc),%a0
        lea     aes_msg(%pc),%a1
        move.l  %a1,(%a0)               | ev_mmgpbuff: our own (MU_MESAG is not asked for, but the AES may look)
        bsr     aes_trap
        move.l  24(%sp),%a0
        lea     aes_intout+2(%pc),%a1
        moveq   #5,%d1
2:      move.w  (%a1)+,(%a0)+
        dbra    %d1,2b
        rts

        .globl  evnt_timer              | long evnt_timer(long ms)
evnt_timer:
        ctl     24, 2, 1, 0, 0
        lea     aes_intin(%pc),%a0
        move.w  6(%sp),(%a0)            | low word
        move.w  4(%sp),2(%a0)           | high word
        bra     aes_trap

        .globl  graf_mkstate            | long graf_mkstate(short out[4]): out = mouse x, y, buttons, shift keys
graf_mkstate:
        ctl     79, 0, 5, 0, 0
        bra.s   out4

        .globl  graf_handle             | long graf_handle(short out[4]): the VDI handle; out = wchar, hchar, wbox, hbox
graf_handle:
        ctl     77, 0, 5, 0, 0
out4:   bsr     aes_trap
        move.l  4(%sp),%a0
        lea     aes_intout+2(%pc),%a1
        move.w  (%a1)+,(%a0)+
        move.w  (%a1)+,(%a0)+
        move.w  (%a1)+,(%a0)+
        move.w  (%a1)+,(%a0)+
        rts

        .globl  wind_update             | long wind_update(long mode): 1 BEG_UPDATE, 0 END_UPDATE, 3 BEG_MCTRL, 2 END_MCTRL
wind_update:
        ctl     107, 1, 1, 0, 0
        lea     aes_intin(%pc),%a0
        move.w  6(%sp),(%a0)
        bra     aes_trap

| ---- the mouse: one IKBD relative packet through the live mousevec ----
|
| long mouse_packet(long b0, long dx, long dy): the 3-byte packet [b0, dx, dy] (b0 = $F8 | buttons, IKBD bit 1 left,
| bit 0 right; dx, dy signed bytes) handed to *(Kbdvbase() + $10) the way the ROM's IKBD interrupt code does: a0 and
| the long on the stack both point at the packet, and the vector returns with RTS. It runs through Supexec (the
| vector table and the handler are supervisor business) with the SR raised to IPL 6, the level the IKBD/MIDI
| interrupt itself runs at, so a real IKBD interrupt cannot come in half way through. Called from accessory context
| only, never from an interrupt. d2-d7/a2-a6 are saved around the vector (it is ROM code with its own conventions).
        .globl  mouse_packet
mouse_packet:
        lea     mpkt(%pc),%a0
        move.b  7(%sp),(%a0)+
        move.b  11(%sp),(%a0)+
        move.b  15(%sp),(%a0)
        move.w  #34,-(%sp)              | Kbdvbase
        trap    #14
        addq.l  #2,%sp
        lea     mkbdv(%pc),%a0
        move.l  %d0,(%a0)
        pea     sv_mouse(%pc)
        move.w  #38,-(%sp)              | Supexec
        trap    #14
        addq.l  #6,%sp
        rts

sv_mouse:
        movem.l %d2-%d7/%a2-%a6,-(%sp)
        move.w  %sr,-(%sp)
        move.w  %sr,%d0
        move.w  %d0,%d1
        and.w   #0x0700,%d1
        cmp.w   #0x0600,%d1
        bcc.s   1f                      | already at IPL 6 or 7
        and.w   #0xf8ff,%d0
        or.w    #0x0600,%d0
        move.w  %d0,%sr
1:      move.l  mkbdv(%pc),%a0
        move.l  16(%a0),%a1             | mousevec
        lea     mpkt(%pc),%a0
        move.l  %a0,-(%sp)
        jsr     (%a1)
        addq.l  #4,%sp
        move.w  (%sp)+,%sr
        movem.l (%sp)+,%d2-%d7/%a2-%a6
        moveq   #0,%d0
        rts

#ifndef AES_ONLY
| ---- TOS 1.00 keyboard: a make or break byte through the CRC-gated ROM routine ----

        .globl  rom_key_edge            | long rom_key_edge(long scan, long check_room, long ignore_caps)
rom_key_edge:
        lea     key_scan(%pc),%a0
        move.b  7(%sp),(%a0)
        move.b  11(%sp),1(%a0)          | key_check_room
        move.b  15(%sp),2(%a0)          | key_ignore_caps
        pea     sv_rom_key(%pc)
        move.w  #38,-(%sp)              | Supexec
        trap    #14
        addq.l  #6,%sp
        rts

sv_rom_key:
        | The ROM uses d0-d3/a0/a2 and can call the live mouse vector for Alt shortcuts.
        movem.l %d1-%d7/%a0-%a6,-(%sp)
        move.w  %sr,-(%sp)
        move.w  %sr,%d0
        move.w  %d0,%d1
        and.w   #0x0700,%d1
        cmp.w   #0x0600,%d1
        bcc.s   .Lkey_masked
        and.w   #0xf8ff,%d0
        or.w    #0x0600,%d0
        move.w  %d0,%sr
.Lkey_masked:
        moveq   #0,%d0
        move.b  key_scan(%pc),%d0
        lea     0x0db0,%a0             | Iorec(1) on the checked ROM
        suba.l  %a5,%a5
        move.b  key_check_room(%pc),%d1 | modifier makes and breaks bypass the check
        beq.s   .Lkey_call
        | Keep the check and the ROM insert under the same IPL to exclude IKBD input and repeat.
        move.w  8(%a0),%d1             | next tail = (tail + 4), wrapped at size
        addq.w  #4,%d1
        cmp.w   4(%a0),%d1
        bcs.s   .Lkey_compare
        moveq   #0,%d1
.Lkey_compare:
        cmp.w   6(%a0),%d1
        bne.s   .Lkey_call
        | Without Ctrl, these Alt shortcuts go to the mouse vector or increment the dump flag.
        move.b  0x0e1b(%a5),%d1        | live Kbshift, read with IKBD masked
        and.b   #0x0c,%d1
        cmp.b   #0x08,%d1
        bne.w   .Lkey_full
        cmp.b   #0x47,%d0              | Home
        beq.s   .Lkey_call
        cmp.b   #0x48,%d0              | Up
        beq.s   .Lkey_call
        cmp.b   #0x4b,%d0              | Left
        beq.s   .Lkey_call
        cmp.b   #0x4d,%d0              | Right
        beq.s   .Lkey_call
        cmp.b   #0x50,%d0              | Down
        beq.s   .Lkey_call
        cmp.b   #0x52,%d0              | Insert
        beq.s   .Lkey_call
        cmp.b   #0x62,%d0              | dump shortcut
        bne.s   .Lkey_full
.Lkey_call:
        | Bits 5 and 6 are the ROM's Alt+Home and Alt+Insert buttons. With Ctrl down or
        | Alt up the corresponding break would skip mouse emulation and latch the button.
        move.b  0x0e1b(%a5),%d2
        moveq   #0,%d3                 | modifier bits to restore after the ROM call
        cmp.b   #0xc7,%d0
        bne.s   .Lkey_check_insert
        btst    #5,%d2
        bra.s   .Lkey_mouse_break
.Lkey_check_insert:
        cmp.b   #0xd2,%d0
        bne.s   .Lkey_check_caps
        btst    #6,%d2
.Lkey_mouse_break:
        beq.s   .Lkey_check_caps
        moveq   #0x0c,%d3
        move.b  %d2,%d1
        and.b   #0xfb,%d1              | Ctrl off
        or.b    #0x08,%d1              | Alt on
        move.b  %d1,0x0e1b(%a5)
.Lkey_check_caps:
        move.b  key_ignore_caps(%pc),%d1
        beq.s   .Lkey_inject
        moveq   #0x10,%d3
        bclr    #4,0x0e1b(%a5)         | taps translate through the unshifted or shifted table
.Lkey_inject:
        and.b   %d3,%d2
        move.w  %d2,-(%sp)
        move.w  %d3,-(%sp)
        jsr     0xfc29aa
        move.w  (%sp)+,%d3
        move.w  (%sp)+,%d2
        tst.b   %d3
        beq.s   .Lkey_ok
        not.b   %d3
        and.b   %d3,0x0e1b              | retain the ROM's other updates, including button bits
        or.b    %d2,0x0e1b
.Lkey_ok:
        moveq   #0,%d0
        bra.s   .Lkey_done
.Lkey_full:
        moveq   #-1,%d0
.Lkey_done:
        move.w  (%sp)+,%sr
        movem.l (%sp)+,%d1-%d7/%a0-%a6
        rts
#endif

| ---- XBIOS (trap #14) and BIOS (trap #13) beyond crt0.S's ----

        .globl  xb_physbase             | long xb_physbase(void): the displayed screen
xb_physbase:
        move.w  #2,-(%sp)
        bra.s   xb0

        .globl  xb_getrez               | long xb_getrez(void): 0 low, 1 medium, 2 high
xb_getrez:
        move.w  #4,-(%sp)
        bra.s   xb0

        .globl  xb_kbdvbase             | long xb_kbdvbase(void): the keyboard/MIDI vector table
xb_kbdvbase:
        move.w  #34,-(%sp)
        bra.s   xb0

        .globl  xb_vsync                | long xb_vsync(void): wait for the next vertical blank
xb_vsync:
        move.w  #37,-(%sp)
xb0:    trap    #14
        addq.l  #2,%sp
        rts

        .globl  xb_iorec                | long xb_iorec(long dev): the device's IOREC (1 = keyboard)
xb_iorec:
        move.w  6(%sp),-(%sp)
        move.w  #14,-(%sp)
        trap    #14
        addq.l  #4,%sp
        rts

        .globl  xb_setcolor             | long xb_setcolor(long index, long color): the old color; color -1 reads only
xb_setcolor:
        move.w  10(%sp),-(%sp)          | color (low word)
        move.w  8(%sp),-(%sp)           | index (low word)
        move.w  #7,-(%sp)
        trap    #14
        addq.l  #6,%sp
        rts

        .globl  xb_keytbl               | long xb_keytbl(long unshift, long shift, long caps): -> {unshift, shift, caps}
xb_keytbl:                              | pointers to the three 128-byte tables; -1 keeps a table
        move.l  12(%sp),-(%sp)          | caps
        move.l  12(%sp),-(%sp)          | shift
        move.l  12(%sp),-(%sp)          | unshift
        move.w  #16,-(%sp)
        trap    #14
        lea     14(%sp),%sp
        rts

        .globl  bi_kbshift              | long bi_kbshift(long mode): the shift-key state byte; mode -1 reads only
bi_kbshift:
        move.w  6(%sp),-(%sp)
        move.w  #11,-(%sp)
        trap    #13
        addq.l  #4,%sp
        rts

        .bss
        .balign 4
aes_pb:         .space  24
aes_addrin:     .space  8
aes_addrout:    .space  4
aes_control:    .space  10
aes_global:     .space  30
aes_intin:      .space  32
aes_intout:     .space  14
aes_msg:        .space  16
mkbdv:          .space  4
mpkt:           .space  4
#ifndef AES_ONLY
key_scan:       .space  1
key_check_room: .space  1
key_ignore_caps: .space 1
#endif
        .balign 2
