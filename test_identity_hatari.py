"""Exercise Session identification through GEM and read the rendered ROM glyphs."""
import os


def session_reader(bench,rom):
    from test_studio_hatari import until
    until(lambda: bench.screenshot("session-ready").getpixel((351,2))==(0,170,136),
          "Session did not open")
    rom=rom.read_bytes()

    def glyph(frame,x,y):
        bg=frame.getpixel((299,196))
        return bytes(sum((frame.getpixel((x+bit,2*(y+row)))!=bg) << (7-bit)
                         for bit in range(8)) for row in range(8))

    # Locate the active 8x8 ROM font using a fixed Session label on the screen.
    frame=bench.screenshot("session-font")
    sample=glyph(frame,300,98)
    bases=[i-ord("M") for i in range(ord("M"),len(rom)-2048) if rom[i]==sample[0]
           and rom[i:i+2048:256]==sample]
    bases=[base for base in bases if all(glyph(frame,300+8*i,98)==
           rom[base+ord(c):base+ord(c)+2048:256] for i,c in enumerate("MIDI model"))]
    assert bases,"could not identify the on-screen font"
    base=bases[0]

    def read(frame,x,y,n):
        alphabet={rom[base+c:base+c+2048:256]:chr(c) for c in range(32,127)}
        return "".join(alphabet.get(glyph(frame,x+8*i,y),"?") for i in range(n))

    return read


def exercise(bench,rom):
    from test_studio_hatari import until

    bench.launch()
    assert bytes.fromhex("f0 7e 10 06 01 f7") in bench.sent()
    bench.key("0x05")
    read=session_reader(bench,rom)

    def expect(label):
        def visible():
            f=bench.screenshot("identity-check")
            return read(f,390,98,len(label))==label
        until(visible,label,5)
        print("PASS displayed",label,flush=True)

    expect("No reply")
    broadcast=bytes.fromhex("f0 7e 7f 06 01 f7")

    def query(payload):
        before=len(bench.sent())
        bench.click(225,101)
        until(lambda: broadcast in bench.sent()[before:],"missing identity request")
        if payload:
            os.write(bench.midi,payload)

    def packet(family,addr=16,member=0):
        return bytes([240,126,addr,6,2,65,family,1,member,0,0,0,1,2,247])

    for code,name in ((14,"VS-1680"),(42,"VS-1880 / VS-1824"),(20,"VS-880EX"),
                      (41,"VSR-880"),(47,"VS-890"),(64,"VS-2480 family"),
                      (97,"VS-2400CD"),(112,"VS-2000 family")):
        reply=packet(code)
        query(reply[:7]+bytes([248])+reply[7:])
        expect(name)
    query(packet(14,member=1))
    expect("Roland 0E01/0100")
    query(bytes.fromhex("f0 7e 10 06 02 00 20 33 01 02 03 04 00 00 00 01 f7"))
    expect("Mfr 002033 0102/0304")
    query(packet(14,addr=4)+packet(42,addr=3))
    expect("Multiple devices")
    assert read(bench.screenshot("multiple-devices"),97,99,2)=="17"
    query(packet(14)[:-1])
    expect("No reply")
    query(packet(14,addr=3))
    expect("VS-1680")
    f=bench.screenshot("session-model")
    assert read(f,97,99,1)=="4" and read(f,374,109,1)=="4"
    assert read(f,505,109,4).strip().isdigit()
    print("PASS selected responding ID 4 and displayed elapsed milliseconds",flush=True)
    bench.key("q")
    until(lambda:"Pterm(0)" in bench.trace(),"Studio did not exit normally")
    bench.control("hatari-shortcut quit")
