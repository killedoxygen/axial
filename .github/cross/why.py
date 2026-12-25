"""Reads what the thorough compiler wrote about inlining: why a method stayed a call of its own."""
import re
FIELD=re.compile(r"(\w+)='([^']*)'")
def read(files,watch):
    """One row for every call of a watched method in code of C2, and the whole text of the compilations in which one stayed a call."""
    rows=[]; texts=[]; done={}
    for file in files:
        with open(file,encoding='utf8',errors='replace') as f:
            first=f.readline()+f.readline()
            if 'C2 ' not in first and 'C2 ' not in f.readline():continue
            task=None
            for l in f:
                l=l.strip()
                if l.startswith('<task '):
                    a=dict(FIELD.findall(l)); task=dict(root=short(a.get('method','')),id=a.get('compile_id'),osr=a.get('compile_kind')=='osr',at=float(a.get('stamp','0'))); names={}; seen={}; stack=[]; call=None; text=[l]; stayed=False; mine=[]; continue
                if task is None:continue
                text.append(l)
                if l.startswith('<klass ') or l.startswith('<type '):
                    a=dict(FIELD.findall(l)); names[a['id']]=a.get('name','')
                elif l.startswith('<method '):
                    a=dict(FIELD.findall(l)); seen[a['id']]=dict(name=names.get(a.get('holder'),'?').split('/')[-1].split('.')[-1]+'.'+a.get('name','?'),bytes=int(a.get('bytes',0)),ran=int(a.get('iicount',0)),compiled=a.get('level') or a.get('compiler') or '')
                elif l.startswith('<parse '):stack.append(dict(FIELD.findall(l)).get('method'))
                elif l.startswith('</parse'):stack and stack.pop()
                elif l.startswith('<call '):call=dict(FIELD.findall(l))
                elif l.startswith(('<inline_fail','<inline_success')) and call:
                    m=seen.get(call.get('method'),{}); why=dict(FIELD.findall(l)).get('reason','')
                    if m.get('name') in watch:
                        ok=l.startswith('<inline_success'); caller=seen.get(stack[-1],{}) if stack else {}
                        mine.append([m['name'],ok,why,caller.get('name'),len(stack),int(call.get('count',-9)),round(float(call.get('prof_factor',-9)),3),m['bytes'],m['ran'],m['compiled'],caller.get('ran')])
                        stayed|=not ok
                    call=None
                elif l.startswith('<task_done'):
                    size=dict(FIELD.findall(l)); name=(task['root'],task['osr']); done[name]=done.get(name,0)+1
                    rows+=[[task['at'],task['root'],task['osr'],task['id'],int(size.get('success',1)),int(size.get('nmsize',0)),int(size.get('inlined_bytes',0)),*m] for m in mine]
                    if stayed:texts.append('\n'.join(text))
                    task=None
    return rows,texts,done
def short(m):
    """'net.minecraft.util.Mth lerp2 (DDDDDD)D' -> 'Mth.lerp2'"""
    p=m.split(' '); return p[0].split('.')[-1].split('/')[-1]+'.'+(p[1] if len(p)>1 else '')
