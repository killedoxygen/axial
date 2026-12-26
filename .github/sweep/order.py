"""A mod that only writes down when the loader asks for shaders and sounds, sends messages between mods and ends the loading."""
from pathlib import Path
import os, subprocess as sp, zipfile
KINDS={
 'forge':dict(p='net.minecraftforge',bus='net.minecraftforge.eventbus.api',client='net.minecraftforge.client.event',java='17',toml='mods.toml',
  start='public OrderCheck(){IEventBus bus=net.minecraftforge.fml.javafmlmod.FMLJavaModLoadingContext.get().getModEventBus();',add='bus.addListener(EventPriority.LOWEST,false,%s.class,e->say("%s"));',
  api='public interface IEventBus{<T extends Event>void addListener(EventPriority p,boolean c,Class<T> t,java.util.function.Consumer<T> f);}'),
 'neoforge':dict(p='net.neoforged',bus='net.neoforged.bus.api',client='net.neoforged.neoforge.client.event',java='21',toml='neoforge.mods.toml',
  start='public OrderCheck(IEventBus bus){',add='bus.addListener(%s.class,e->say("%s"));',
  api='public interface IEventBus{<T extends Event>void addListener(Class<T> t,java.util.function.Consumer<T> f);}')}
# When the models begin to wait for the mods and when they go on, and whose code runs in the setup, every 40 ms.
WATCH=r"""
 static volatile boolean ended;
 static void watch(){Thread t=new Thread(()->{StringBuilder all=new StringBuilder();boolean waits=false;java.util.Map<String,String> last=new java.util.HashMap<>();java.util.Map<String,Long> since=new java.util.HashMap<>();ThreadGroup g=Thread.currentThread().getThreadGroup();while(g.getParent()!=null)g=g.getParent();
  long from=System.nanoTime();Thread[] some=new Thread[600];
  try{for(int n=0;!ended&&System.nanoTime()-from<600_000_000_000L;n++){long at=java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime();int c=g.enumerate(some,true);boolean now=false;
   for(int i=0;i<c;i++)if(some[i].getName().equals("Wait for mods"))for(StackTraceElement e:some[i].getStackTrace())if(e.getClassName().equals("java.util.concurrent.CompletableFuture"))now=true;
   if(now!=waits){waits=now;say(now?"models-wait":"models-go-on");}
   // What the thread of the game does all that time.
   if(n%80==0)for(int i=0;i<c;i++)if(some[i].getName().equals("Render thread")){StackTraceElement[] r=some[i].getStackTrace();all.append("#").append(at).append(" game ").append(some[i].getState());for(int k=0;k<r.length&&k<45;k++)all.append(" < ").append(r[k].getClassName()).append('.').append(r[k].getMethodName());all.append('\n');}
   if(n%5==0)for(int i=0;i<c;i++){String name=some[i].getName();boolean game=name.equals("Render thread")||name.equals("main");if(!game&&!name.startsWith("modloading-worker")&&!name.startsWith("ForkJoinPool-"))continue;name+=" #"+some[i].getId();
    StackTraceElement[] s=some[i].getStackTrace();String key=whose(s,game);if(!key.equals(last.getOrDefault(name,""))){last.put(name,key);since.put(name,at);all.append(at).append('\t').append(name).append('\t').append(key).append('\n');}
    // Where a step stands that takes more than a second.
    else if(!key.isEmpty()&&at-since.get(name)>1000){since.put(name,Long.MAX_VALUE/2);all.append("#").append(at).append(' ').append(name).append(' ').append(some[i].getState());for(int k=0;k<s.length&&k<60;k++)all.append(" < ").append(s[k].getClassName()).append('.').append(s[k].getMethodName());all.append('\n');}}
   Thread.sleep(8);}}catch(InterruptedException e){}
  try(java.io.FileWriter w=new java.io.FileWriter("ordercheck-setup.txt")){w.write(all.toString());}catch(java.io.IOException e){}},"Order check");t.setDaemon(true);t.start();}
 static String whose(StackTraceElement[] s,boolean game){boolean loader=false;
  for(int i=s.length-1;i>=0;i--){String c=s[i].getClassName();if(c.endsWith("DeferredWorkQueue")||!game&&(c.startsWith("net.minecraftforge.fml.")||c.startsWith("net.neoforged.fml."))){loader=true;continue;}
   if(!loader||c.matches("(java|jdk|sun|kotlin|net\\.minecraftforge|net\\.neoforged|net\\.minecraft|com\\.mojang|com\\.google|it\\.unimi|org\\.spongepowered|thedarkcolour)\\..*"))continue;
   String[] p=c.split("\\.");return String.join(".",java.util.Arrays.copyOf(p,Math.min(p.length,4)));}
  return loader?"loader":"";}
"""
def jar(loader,lab):
    k=KINDS[loader]; src=lab/'order-src'; out=lab/'order-out'; out.mkdir(parents=True); own=[]
    def put(name,text):
        pack,cls=name.rsplit('.',1); f=src/(name.replace('.','/')+'.java'); f.parent.mkdir(parents=True,exist_ok=True); f.write_text(f'package {pack};\n{text}'); return f
    b=k['bus']; put(b+'.Event','public class Event{}'); put(b+'.IEventBus',k['api']); put(b+'.EventPriority','public enum EventPriority{HIGHEST,HIGH,NORMAL,LOW,LOWEST}')
    put(k['p']+'.fml.common.Mod','import java.lang.annotation.*; @Retention(RetentionPolicy.RUNTIME) @Target(ElementType.TYPE) public @interface Mod{String value();}')
    put('net.minecraftforge.fml.javafmlmod.FMLJavaModLoadingContext','public class FMLJavaModLoadingContext{public static FMLJavaModLoadingContext get(){return null;} public '+b+'.IEventBus getModEventBus(){return null;}}')
    marks=[(k['p']+'.fml.event.lifecycle.'+n,n) for n in('FMLCommonSetupEvent','FMLClientSetupEvent','InterModEnqueueEvent','InterModProcessEvent','FMLLoadCompleteEvent')]+[(k['client']+'.RegisterShadersEvent','RegisterShadersEvent'),(k['client']+'.sound.SoundEngineLoadEvent','SoundEngineLoadEvent')]
    for name,_ in marks:put(name,f'public class {name.rsplit(".",1)[1]} extends {b}.Event{{}}')
    # When the finished models are handed to the mods.
    put(k['client']+'.ModelEvent',f'public class ModelEvent extends {b}.Event{{public static class ModifyBakingResult extends {b}.Event{{}}}}'); marks.append((k['client']+'.ModelEvent.ModifyBakingResult','ModifyBakingResult'))
    main=put('ordercheck.OrderCheck',f'import {b}.*;\n@{k["p"]}.fml.common.Mod("ordercheck") public class OrderCheck{{ {k["start"]}'+'say("start");watch();'+''.join(k['add']%(n,s) for n,s in marks)+'} '+WATCH+' static synchronized void say(String what){if(what.equals("FMLLoadCompleteEvent"))ended=true;String s="ORDERCHECK "+what+" "+java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime()+" "+Thread.currentThread().getName();System.out.println(s);try(java.io.FileWriter w=new java.io.FileWriter("ordercheck.txt",true)){w.write(s+"\\n");}catch(java.io.IOException e){}} }')
    bin_=Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('javac.exe' if os.name=='nt' else 'javac')
    sp.run([bin_,'-nowarn','--release',k['java'],'-d',out,*src.rglob('*.java')],check=True)
    to=lab/'ordercheck.jar'
    with zipfile.ZipFile(to,'w') as z:
        for f in (out/'ordercheck').glob('*.class'):z.write(f,'ordercheck/'+f.name)
        z.writestr('META-INF/'+k['toml'],'modLoader="javafml"\nloaderVersion="[1,)"\nlicense="none"\n[[mods]]\nmodId="ordercheck"\nversion="1"\ndisplayName="Order check"\n'); z.writestr('pack.mcmeta','{"pack":{"pack_format":15,"description":"order"}}')
    return to

def wait(loader,lab,phase,seconds=0):
    """A mod before all others that needs very long to set itself up. Where the mods take turns, all of them are late, and the models are long made."""
    k=KINDS[loader]; src=lab/'wait-src'; out=lab/'wait-out'; out.mkdir(parents=True); b=k['bus']; event=k['p']+'.fml.event.lifecycle.'+dict(common='FMLCommonSetupEvent',client='FMLClientSetupEvent')[phase]
    def put(name,text):
        pack,cls=name.rsplit('.',1); f=src/(name.replace('.','/')+'.java'); f.parent.mkdir(parents=True,exist_ok=True); f.write_text(f'package {pack};\n{text}')
    put(b+'.Event','public class Event{}'); put(b+'.IEventBus',k['api']); put(b+'.EventPriority','public enum EventPriority{HIGHEST,HIGH,NORMAL,LOW,LOWEST}')
    put(k['p']+'.fml.common.Mod','import java.lang.annotation.*; @Retention(RetentionPolicy.RUNTIME) @Target(ElementType.TYPE) public @interface Mod{String value();}')
    put('net.minecraftforge.fml.javafmlmod.FMLJavaModLoadingContext','public class FMLJavaModLoadingContext{public static FMLJavaModLoadingContext get(){return null;} public '+b+'.IEventBus getModEventBus(){return null;}}')
    put(event,f'public class {event.rsplit(".",1)[1]} extends {b}.Event{{}}')
    add=k['add'].replace('say("%s")','hold()')%event
    put('longwait.LongWait',f'''import {b}.*;
@{k["p"]}.fml.common.Mod("longwait") public class LongWait{{ {k["start"].replace("OrderCheck","LongWait")}{add}}} static void hold(){{say("begins");long from=System.nanoTime(),seen=from;String last="never";int only={seconds};boolean two=false;long parked=0;int dumps=0;
   try{{while(only==0){{Thread.sleep(250);long now=System.nanoTime();int setups=0;boolean waits=false;
    for(java.util.Map.Entry<Thread,StackTraceElement[]> t:Thread.getAllStackTraces().entrySet()){{if(t.getKey().getClass().getName().endsWith("Setup$Worker"))setups++;for(StackTraceElement e:t.getValue())if(e.getClassName().endsWith(".ModelBakery")){{if(t.getKey().getState()!=Thread.State.RUNNABLE)waits=true;seen=now;last=java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime()+" "+t.getKey().getName();for(int i=0;i<t.getValue().length&&i<14;i++)last+=" < "+t.getValue()[i].getClassName()+"."+t.getValue()[i].getMethodName();break;}}}}
    // A second thread of the setup, and where all stand when a model step waits long.
    if(setups>1&&!two){{two=true;say("second setup thread");}}
    if(!waits)parked=0;else if(parked==0)parked=now;
    if(parked>0&&dumps<2&&now-parked>(25+10L*dumps)*1_000_000_000L){{dumps++;say("models stand still");try(java.io.FileWriter w=new java.io.FileWriter("longwait-stacks.txt",true)){{w.write("== "+java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime()+"\\n");for(java.util.Map.Entry<Thread,StackTraceElement[]> t:Thread.getAllStackTraces().entrySet()){{w.write(t.getKey().getName()+" ["+t.getKey().getClass().getName()+"] "+t.getKey().getState()+"\\n");for(StackTraceElement e:t.getValue())w.write("    "+e+"\\n");}}}}catch(java.io.IOException e){{}}}}
    if(now-from>45_000_000_000L&&now-seen>5_000_000_000L||now-from>120_000_000_000L)break;}}if(only>0)Thread.sleep(only*1000L);}}catch(InterruptedException e){{}}say("ends, models last made at "+last);}}
   static void say(String what){{String s="LONGWAIT "+what+" "+java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime()+" "+Thread.currentThread().getName();System.out.println(s);try(java.io.FileWriter w=new java.io.FileWriter("longwait.txt",true)){{w.write(s+"\\n");}}catch(java.io.IOException e){{}}}} }}''')
    bin_=Path(os.environ['JAVA_HOME_21_X64'])/'bin'/('javac.exe' if os.name=='nt' else 'javac')
    sp.run([bin_,'-nowarn','--release',k['java'],'-d',out,*src.rglob('*.java')],check=True)
    to=lab/'000-longwait.jar'
    with zipfile.ZipFile(to,'w') as z:
        for f in (out/'longwait').glob('*.class'):z.write(f,'longwait/'+f.name)
        z.writestr('META-INF/'+k['toml'],'modLoader="javafml"\nloaderVersion="[1,)"\nlicense="none"\n[[mods]]\nmodId="longwait"\nversion="1"\ndisplayName="Long wait"\n'); z.writestr('pack.mcmeta','{"pack":{"pack_format":15,"description":"wait"}}')
    return to
