"""What a player with mods looks at: a small built scene, a resource pack with connected textures and other models, a shader pack."""
import io, json, os, struct, zipfile, zlib
from pathlib import Path

def png(w,h,at):
    raw=b''.join(b'\0'+b''.join(bytes(at(x,y)) for x in range(w)) for y in range(h))
    part=lambda k,d:struct.pack('>I',len(d))+k+d+struct.pack('>I',zlib.crc32(k+d))
    return b'\x89PNG\r\n\x1a\n'+part(b'IHDR',struct.pack('>IIBBBBB',w,h,8,6,0,0,0))+part(b'IDAT',zlib.compress(raw))+part(b'IEND',b'')
def tile(r,g,b,edge):
    """A filled square whose lines say which sides are open."""
    return png(16,16,lambda x,y:(255,255,255,255) if 'l' in edge and x<2 or 'r' in edge and x>13 or 't' in edge and y<2 or 'b' in edge and y>13 else (r,g,b,255))
FORMAT={'1.16.5':6,'1.18.2':8,'1.20.1':15,'1.21.1':34,'26.4.1':104}

def pack(version):
    """In the layout of OptiFine, which Continuity, Entity Texture and Model Features and CIT Resewn read, and with changed files of the game itself."""
    z=io.BytesIO(); o='assets/minecraft/optifine/'
    with zipfile.ZipFile(z,'w') as f:
        def put(name,data):f.writestr(name,data if isinstance(data,bytes) else data if isinstance(data,str) else json.dumps(data))
        put('pack.mcmeta',dict(pack=dict(pack_format=FORMAT[version],description='look',**(dict(supported_formats=[1,999],min_format=1,max_format=999) if version not in('1.16.5','1.18.2') else {}))))
        put('assets/minecraft/textures/block/cobblestone.png',png(32,32,lambda x,y:((x*8)&255,(y*8)&255,(x^y)*8&255,255)))
        put('assets/minecraft/models/block/oak_planks.json',dict(parent='block/block',textures=dict(all='block/oak_planks',particle='block/oak_planks'),elements=[dict({'from':[0,0,0],'to':[16,8,16]},faces={s:dict(texture='#all') for s in('north','south','east','west','up','down')}),dict({'from':[4,8,4],'to':[12,16,12]},faces={s:dict(texture='#all') for s in('north','south','east','west','up')})]))
        put('assets/minecraft/lang/en_us.json',{'block.minecraft.stone':'Look Stone'})
        put(o+'ctm/bricks/bricks.properties','method=horizontal\nmatchBlocks=bricks\ntiles=0-3\n')
        for n,e in enumerate(('ltb','tb','rtb','ltrb')):put(o+f'ctm/bricks/{n}.png',tile(60,120,200,e))
        put(o+'ctm/iron/iron.properties','method=random\nmatchBlocks=iron_block\ntiles=0-3\n')
        for n in range(4):put(o+f'ctm/iron/{n}.png',tile(50*n,200-40*n,80,'l'))
        put(o+'cit/sword.properties','type=item\nitems=iron_sword\ntexture=./sword.png\n'); put(o+'cit/sword.png',tile(255,0,200,'lt'))
        put(o+'random/entity/pig/pig2.png',png(64,32,lambda x,y:(40,200,60,255))); put(o+'random/entity/pig/pig.properties','textures.1=2\nweights.1=1\n')
        put('assets/minecraft/textures/entity/pig/pig2.png',png(64,32,lambda x,y:(40,200,60,255)))
        put(o+'emissive.properties','suffix.emissive=_e\n'); put('assets/minecraft/textures/entity/cow/cow_e.png',png(64,32,lambda x,y:(255,255,0,255) if x%8<2 else (0,0,0,0)))
        put(o+'cem/creeper.jem',dict(textureSize=[64,32],models=[dict(part='head',id='head',invertAxis='xy',translate=[0,-18,0],boxes=[dict(coordinates=[-4,18,-4,8,8,8],textureOffset=[0,0]),dict(coordinates=[-2,26,-2,4,8,4],textureOffset=[0,16])])]))
    return z.getvalue()

def files(folder,version,shader):
    """Before the launcher prepares the instance, as a player would have it."""
    for name,data in(('resourcepacks/look.zip',pack(version)),('shaderpacks/look-shader.zip',shader)):
        if data:(folder/name).parent.mkdir(parents=True,exist_ok=True); (folder/name).write_bytes(data)
    (folder/'config').mkdir(exist_ok=True)
    for name in('iris','oculus'):(folder/f'config/{name}.properties').write_text('shaderPack=look-shader.zip\nenableShaders=false\ndisableUpdateMessage=true\n')

X,Y,Z=96,200,96
def commands(version):
    at=lambda x,y,z:f'{X+x} {Y+y} {Z+z}'; fill=lambda a,b,what:f'fill {at(*a)} {at(*b)} minecraft:{what}'; put=lambda x,y,z,what:f'setblock {at(x,y,z)} minecraft:{what}'
    rows=[fill((-6,-1,-12),(30,-1,16),'smooth_stone'),fill((-6,0,-12),(30,12,16),'air')]
    walls=['glass','white_stained_glass','bookshelf','sandstone','bricks','iron_block','cobblestone','oak_planks']
    for n,b in enumerate(walls):rows.append(fill((n*3-4,0,12),(n*3-2,4,12),b))
    for n,b in enumerate(('oak_fence','cobblestone_wall','glass_pane','iron_bars','nether_brick_fence','stone_brick_wall','chain','oak_trapdoor')):rows.append(fill((n*3-4,0,9),(n*3-2,1 if n%2 else 0,9),b))
    for n,b in enumerate(('chest','ender_chest','trapped_chest','red_shulker_box','bell','lectern','enchanting_table','brewing_stand','flower_pot','oak_leaves','grass_block','red_banner','player_head','skeleton_skull','oak_sign','anvil','lantern','torch','cactus','scaffolding')):rows.append(put(n-3,0,6,b))
    rows+=[put(18,0,6,'red_bed[part=foot,facing=south]'),put(18,0,7,'red_bed[part=head,facing=south]')]
    # Beings that stand still, always the same ones.
    for n,b in enumerate(('pig','cow','creeper','sheep','zombie','villager','spider','armor_stand','chicken','horse')):rows.append(f'summon minecraft:{b} {X+n*2.2-3:.1f} {Y} {Z+3} {{NoAI:1b,Silent:1b,NoGravity:1b,PersistenceRequired:1b,Invulnerable:1b,Rotation:[180f,0f],UUID:[I;1,2,3,{n+1}],Variant:0}}')
    rows.append(fill((-14,0,-8),(-14,6,8),'stone')); count='count:1' if version=='1.21.1' else 'Count:1b'
    items='iron_sword diamond_sword shield trident crossbow bow potion splash_potion lingering_potion tipped_arrow player_head creeper_head chest ender_chest red_shulker_box red_banner red_bed oak_fence cobblestone_wall glass_pane iron_bars stone grass_block oak_leaves spawner leather_chestplate elytra filled_map map book writable_book apple fishing_rod carrot_on_a_stick spyglass goat_horn lead cake cauldron conduit decorated_pot sculk_sensor bundle brush amethyst_cluster light barrier lodestone'.split()
    for n,i in enumerate(items):rows.append(f'summon minecraft:item_frame {X-13} {Y+n//16+1} {Z+n%16-8} {{Facing:5b,Fixed:1b,Invulnerable:1b,Item:{{id:"minecraft:{i}",{count}}}}}')
    # The pictures of modifiers lie over the tool, so only a tool with some shows whether they are there.
    if tools():
        for n,i in enumerate(TOOLS):rows.append(f'summon minecraft:item_frame {X-13} {Y+n//16+5} {Z+n%16-8} {{Facing:5b,Fixed:1b,Invulnerable:1b,Item:{{id:"tconstruct:{i}",Count:1b,tag:{{tic_materials:["tconstruct:iron","tconstruct:wood","tconstruct:iron","tconstruct:wood"],tic_upgrades:[{{name:"tconstruct:diamond",level:1}},{{name:"tconstruct:emerald",level:1}}]}}}}}}')
    return rows

TOOLS='pickaxe sledge_hammer vein_hammer mattock pickadze excavator hand_axe broad_axe kama scythe dagger sword cleaver javelin battlesign flint_and_brick sky_staff earth_staff ichor_staff ender_staff swasher longbow crossbow melting_pan war_pick fishing_rod minotaur_axe plate_helmet plate_chestplate plate_leggings plate_boots travelers_shield'.split()
def tools():return 'tinkers' in(os.environ.get('PACK'),os.environ.get('WITHOUT','')[5:])

def spots(name):
    """The same views each time: all of it, the fronts, the beings, the things in frames, and through the glass from behind."""
    views=dict(all=(X+6,Y+4,Z-8,0,18),walls=(X+2,Y+2,Z+6.5,0,0),walls2=(X+13,Y+2,Z+6.5,0,0),beings=(X+4,Y+1.2,Z-1,0,10),frames=(X-8.5,Y+1.2,Z,90,0),behind=(X+4,Y+3,Z+17,180,10))
    if tools():views=dict(tools=(X-9.3,Y+4.4,Z-4,90,0),tools2=(X-9.3,Y+4.4,Z+4,90,0))
    return [s for k,(x,y,z,yaw,pitch) in views.items() for s in(f'at {x} {y} {z} {yaw} {pitch}','sleep 1',f'picture {name}-{k}')]

def before(version):
    """The blocks for 1.7.10 and 1.12.2."""
    names='glass stained_glass bookshelf sandstone brick_block iron_block cobblestone planks'.split(); rows=[]
    ground=[(x,-1,z,'stone') for x in range(-6,30) for z in range(-12,17)]
    rows+=[f'setblock {X+x} {Y+y} {Z+z} minecraft:{b}' for x,y,z,b in ground]
    for n,b in enumerate(names):rows+=[f'setblock {X+n*3-4+x} {Y+y} {Z+12} minecraft:{b}' for x in range(3) for y in range(5)]
    for n,b in enumerate('fence cobblestone_wall glass_pane iron_bars nether_brick_fence wool leaves log'.split()):rows+=[f'setblock {X+n*3-4+x} {Y} {Z+9} minecraft:{b}' for x in range(3)]
    for n,b in enumerate('chest ender_chest enchanting_table brewing_stand flower_pot grass anvil torch cactus furnace crafting_table lapis_ore'.split()):rows.append(f'setblock {X+n*2-4} {Y} {Z+6} minecraft:{b}')
    return rows
