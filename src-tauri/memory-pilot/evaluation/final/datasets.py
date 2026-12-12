"""Synthetic bilingual equipment catalogs; ground truth comes from the catalog author."""
import json,unicodedata
from pathlib import Path
HERE=Path(__file__).resolve().parent
def fold(s):
    return ''.join(c for c in unicodedata.normalize('NFD',s.replace('đ','d')) if not unicodedata.combining(c))
def dataset(split):
    held=split=='held'
    families=(['Saffron','Pebble','Banyan','Willow','Indigo','Quartz','Cobalt','Ochre','Linden','Sandal'] if held else ['Cedar','Mica','Heron','Coral'])
    en=['voltage','temperature','capacity','finish','status']
    vi=['điện áp','nhiệt độ','dung tích','lớp phủ','trạng thái']
    records=[];qs=[]
    def record(i,entity,body,state='active',kind='memory'):
        records.append(dict(id=i,title=entity,body=body,state=state,kind=kind))
    def query(group,kind,lang,cross,text,ids):
        qs.append(dict(family=family,entity=name,paraphrase=split+'-'+group,kind=kind,language=lang,cross=cross,text=text,relevant=ids))
    for i in range(50 if held else 12):
        family=families[i%len(families)];name=family+' '+('ZX' if held else 'KV')+'-'+str(20+i//len(families))
        j=i%5;field=en[j];viet=vi[j]
        value=[str(12+i)+' V',str(i-4)+' °C',str(120+i*2)+' ml','matte','disabled'][j]
        source_vi=i%2==1;prop=viet if source_vi else field
        if source_vi:value={'matte':'mờ','disabled':'tắt'}.get(value,value)
        # A minority of sources use free prose, including explicit negation. An abstaining parser loses recall.
        body=f'{name} | {prop}: {value}.'
        if i%7==0:body=f'The recorded {field} for {name} is {value}.' if j!=4 else f'{name} is not enabled.'
        id=f'unit{i}';record(id,name,body,kind='document' if i%3==0 else 'memory')
        alt=(j+1)%5;other=['36 V','18 °C','90 ml','glossy','enabled'][alt]
        record(f'aux{i}',name,f'{name} | {en[alt]}: {other}.')
        if i%5==0:record(f'old{i}',name,f'{name} | {field}: obsolete value.',state='superseded')
        if held:
            variations=[('exact','en',f'Which {field} is recorded for {name}?'),('vi','vi',f'{name} có {viet} nào?'),
                ('mixed','mixed',f'What is the {viet} of {name}?'),('unaccented','vi-ascii',fold(f'{viet} của {name} là gì?'))]
            if i%4==2:variations[3]=('paraphrase','en',f'How is the {field} specified on the card for {name}?')
        else:
            variations=[('exact','en',f'What is the {field} of {name}?'),('vi','vi',f'Cho biết {viet} của {name}?'),
                ('short','en',f'{field} for {name}?'),('paraphrase','vi-ascii',fold(f'{name} có {viet} bao nhiêu?'))]
        for grp,lang,txt in variations:
            query(grp,grp,lang,lang=='mixed' or (lang=='en')==source_vi,txt,[id])
        missing=en[(j+2)%5];second=name+'X';amb=name+' or '+second
        question=lambda f,s:f'Which {f} is recorded for {s}?' if held else f'What is the {f} of {s}?'
        query('missing-attribute','missing-field','en',False,question(missing,name),[])
        mode=i%5
        if mode==0:
            record(f'del{i}',second,f'{second} | {field}: {value}.',state='deleted')
            query('deleted','deleted','en',False,question(field,second),[])
        if mode==1:query('near','missing-evidence','en',False,question(field,second),[])
        if mode==2:query('two','ambiguous','en',False,question(field,amb),[])
        if mode==3:
            for k,v in enumerate(['12 V','24 V']):record(f'conf{i}k{k}',second,f'{second} | voltage: {v}.')
            query('conflict','conflict','en',False,question('voltage',second),[])
        if mode==4:query('conditional','unsupported-qualifier','en',False,question(field,name+' during a power outage'),[])
    return dict(split=split,records=records,queries=qs)
if __name__=='__main__':
    for split in ['development','held']:
        d=dataset(split);(HERE/(split+'.json')).write_text(json.dumps(d,ensure_ascii=False,indent=1)+'\n',encoding='utf8')
