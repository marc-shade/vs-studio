/* Flat layout for a position-independent TOS program: text+rodata, data, bss,
   in that order, starting at _base (0 unless overridden, which build.sh does
   once to prove the binary does not depend on its load address). */
OUTPUT_ARCH(m68k)
ENTRY(_start)
SECTIONS
{
  PROVIDE(_base = 0);   /* build.sh links a second time with --defsym=_base=0x20000 */
  . = _base;
  .text : {
    *crt0.o(.text)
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
