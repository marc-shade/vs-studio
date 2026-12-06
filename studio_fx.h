typedef struct {
    const char *name;
    int address, width, low, high;
} FxParam;
int fx_catalog_load(void);
int fx_field(int algorithm,int index,FxParam *field);
const char *fx_algorithm_name(int algorithm);
