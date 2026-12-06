OUTPUT_ARCH(m68k)
ENTRY(_start)
SECTIONS
{
  PROVIDE(_base = 0);   /* build.sh links a second time with --defsym=_base=0x20000 */
  . = _base;
  .text : {
    /* These assembly stubs address small private buffers relative to the PC. */
    *crt0.o(.text .bss)
    *studio_platform.o(.text .bss)
    *identity.o(.text .bss)
    *check.o(.text .bss)
    *remote_io.o(.text .bss)
    *studio_ui.o(.text.startup)
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(2);
  }
  _etext = .;
  .data : {
    *(.data .data.*)
    . = ALIGN(2);
  }
  _edata = .;
  .bss : {
    *(.bss .bss.*)
    *(COMMON)
    . = ALIGN(4);
    *(.stack)          /* crt0.S's two stacks, last: the program's own variables stay near its code */
    . = ALIGN(2);
  }
  _end = .;
  /DISCARD/ : { *(.comment) *(.note.*) *(.eh_frame) *(.debug*) }
}
