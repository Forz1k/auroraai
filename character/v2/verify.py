import bpy as b,json,hashlib
from pathlib import Path
b.ops.wm.open_mainfile(filepath=str(Path('Aurora_Character_Master.blend').resolve()),load_ui=False,use_scripts=False)
body=b.data.objects['BaseBody']
rig=b.data.objects['AuroraHumanoidRig_V2']
images=[im for im in b.data.images if im.source=='FILE']
report=dict(height=body.dimensions.z,vertices=len(body.data.vertices),uv=len(body.data.uv_layers),bones=len(rig.data.bones),textures=[(im.name,im.size[:],bool(im.packed_file)) for im in images],weights=[(k.name,k.value) for k in body.data.shape_keys.key_blocks],collections=[c.name for c in b.data.collections])
assert abs(report['height']-1.68)<.00001 and report['bones']==59
assert all(im.packed_file for im in images)
Path('master-qa.json').write_text(json.dumps(report,indent=2))
Path('skeleton.json').write_text(json.dumps(dict(id=rig.name,space='Blender Z-up, metres',bones=[dict(name=j.name,parent=j.parent.name if j.parent else None,rest=[list(row) for row in j.matrix_local]) for j in rig.data.bones]),indent=2))

