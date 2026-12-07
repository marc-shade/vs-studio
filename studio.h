typedef unsigned char Byte;
typedef unsigned short Word;
typedef unsigned long Tick;
#ifdef STUDIO_PHASE_PROBE
void probe_mark(const char code[2]);
#else
#define probe_mark(code) ((void)0)
#endif
typedef struct { Word tick; Byte status, a, b, reserved; } Event;
#define MAX_EVENTS 4096
#define MAX_BARS 128
#define BAR 96
#define SONG_LIMIT (MAX_BARS * BAR)
typedef struct {
    int count, bars, bpm;
    Event events[MAX_EVENTS];
} Song;
extern Song *song;
extern const char *notice;
extern int dirty;
#define MIX_METERS 26 /* 16 track strips followed by 10 input strips */
extern int meter[MIX_METERS];
extern int meter_stream; /* -1 until the recorder reports a mode or the user sets it. */
void buffer_midi_input(void);
void read_mixer_positions(void),request_data(int a,int b,int c,int n);
extern void midi_write(long last, const Byte *bytes);
extern long gd_malloc(long bytes), gd_fopen(const char *name,long mode);
extern long gd_fread(long handle,long count,void *p), gd_fwrite(long handle,long count,const void *p);
extern long gd_fclose(long h), gd_fcreate(const char *name,long attr),gd_fdelete(const char *name);
extern long gd_frename(const char *oldname,const char *newname);
extern long gd_fseek(long offset,long handle,long mode);
int insert_event(Song *s,int tick,int st,int a,int b);
int lower_event(const Song *s,int tick);
int studio_files_init(void);
int save_song(int slot);
int create_midi_session(void);
void recorder_setup_byte(int bank,int offset,int value);
void recorder_song_byte(int offset,int value);
int load_song(int slot);
int commit_temp_file(const char *tmp,const char *final,const char *backup);
void joystick_load(void),joystick_draw(void),joystick_press(int input,int page);
int joystick_click(int x,int y);
void trim_mix(int step,int pan),transport_key(int key);
void open_takes(void),close_takes(void);
void draw_takes(int entering);
void click_takes(int x,int y);
void move_take_selection(int dx,int dy);
void observe_take(int track,int value);
void service_takes(void);


void open_audio(void),draw_audio(void),audio_number_feedback(void),audio_service(void),audio_apply(void);
int click_audio(int x,int y),audio_key(int c);
void audio_reply(const Byte *p,int n);

extern int routing_slot;
int routing_busy(void);
void routing_begin(int recall),routing_service(void);
void routing_receive(int b,int c,const Byte *p,int n);

void receive_strip_mode(int bank,int offset,int value);
void apply_fx_algorithm(void),open_fx_unit(int unit);

#ifdef MIX_TRACE
void mixtrace_start(void),mixtrace_finish(void),mixtrace_poll(Tick now);
void mixtrace_rx(int value),mixtrace_tx(long end,const Byte *p),mixtrace_key(int raw);
void mixtrace_input(Tick now,const short *m,int joy,int edges,int page);
#endif

#ifdef VS_CONTROL_DRIVE
void studio_control_open(void),studio_control_poll(Tick now,int pressed);
typedef struct {
    int page,desk,strip,bank,track,pending,playing,recording_requested,audio_waiting;
} StudioControlState;
int studio_control_action(int op,const int args[4],int pressed,StudioControlState *state,Tick now);
int studio_audio_waiting(void);
void studio_control_release(void);
const Word *studio_frame(void);
#endif

extern const char *identity_model;
extern int identity_device,identity_ms;
void identity_begin(int all),identity_receive(const Byte *packet,int size);
int identity_tick(Tick now);
void identity_input_drained(void);
unsigned identity_generation(void);
