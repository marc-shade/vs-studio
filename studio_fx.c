#include "studio.h"
#include "studio_fx.h"

static Byte *catalog;
static long length;
static int word(const Byte *p) {return (p[0]<<8)|p[1];}
static const char *string_at(int pos) {
    if(pos<220 || pos>=length) return 0;
    for(long i=pos;i<length && i-pos<=80;i++) {
        if(!catalog[i]) return (const char *)(catalog+pos);
        if(catalog[i]<32 || catalog[i]>126) break;
    }
    return 0;
}
int fx_catalog_load(void) {
    long f=gd_fopen("VSTUDIO.RSC",0);
    if(f<0) return 0;
    length=gd_fseek(0,f,2);
    if(length>=220 && length<=65535 && gd_fseek(0,f,0)==0) {
        Byte *p=(Byte *)gd_malloc(length);
        if((long)p>0 && gd_fread(f,length,p)==length &&
           p[0]=='F' && p[1]=='X' && p[2]=='0' && p[3]=='1') catalog=p;
    }
    gd_fclose(f);
    return catalog!=0;
}
const char *fx_algorithm_name(int algorithm) {
    if(!catalog || algorithm<0 || algorithm>=36) return 0;
    return string_at(word(catalog+4+6*algorithm));
}
int fx_field(int algorithm,int index,FxParam *field) {
    if(!fx_algorithm_name(algorithm)) return 0;
    const Byte *group=catalog+4+6*algorithm;
    int count=word(group+4), start=word(group+2);
    if(count>114 || count<1 || start<220 || start+8*count>length) return 0;
    if(index<0 || index>=count) return 0;
    const Byte *p=catalog+start+8*index;
    field->address=p[0];field->width=p[1];
    field->low=(short)word(p+2);field->high=(short)word(p+4);
    field->name=string_at(word(p+6));
    if(!field->name || field->address<14 || field->address+field->width>128 ||
       (field->width!=1 && field->width!=2) || field->low>field->high) return 0;
    return count;
}
