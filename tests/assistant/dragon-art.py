#!/usr/bin/env python3
"""Asset contracts: real pose silhouettes, registered native eyes, gutters and bounds."""
import importlib.util
import json
import re
from pathlib import Path
import unittest
import cv2
import numpy as np
from PIL import Image
ROOT=Path(__file__).resolve().parents[2]
spec=importlib.util.spec_from_file_location('pack',ROOT/'tools/dragon/pack.py')
pack=importlib.util.module_from_spec(spec);spec.loader.exec_module(pack)

class DragonArt(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.meta=json.loads((pack.ART/'poses.json').read_text())
        cls.keys=pack.extract(pack.ART/'hover-source.png')
        cls.faces=np.array(Image.open(pack.OUT/'faces.webp'))

    def test_flight_rows_match_registered_keys_and_move_the_wing(self):
        body = Image.open(pack.OUT / 'body.webp').convert('RGBA')
        flight = Image.open(pack.OUT / 'flight.webp').convert('RGBA')
        self.assertEqual(flight.size, (12 * 240, 3 * 240))
        for row, (key, tip) in enumerate(((309, 152), (417, 83), (327, 64))):
            x, y = key % 24 * 240, key // 24 * 240
            original = np.array(body.crop((x, y, x+240, y+240)))
            start = np.array(flight.crop((0, row*240, 240, (row+1)*240)))
            np.testing.assert_array_equal(start[start[:,:,3]>0], original[original[:,:,3]>0])
            tips = []
            for cell in (3, 9):
                sample = np.array(flight.crop((cell*240, row*240, (cell+1)*240, (row+1)*240)))
                wing = sample[50:150, tip, 3]
                tips.append(np.where(wing>128)[0].min())
            self.assertGreater(abs(tips[0]-tips[1]), 20)

    def test_landing_endpoints_registration_and_visible_silhouettes(self):
        import itertools
        rects = [tuple(map(int, row)) for row in re.findall(
            r"\{(-?\d+), (-?\d+), (\d+), (\d+)\}",
            (ROOT/'shell/assistant/landing-frames.luau').read_text())]
        self.assertEqual(len(rects), 9*15)
        with Image.open(pack.OUT/'landing.webp') as sheet, Image.open(pack.OUT/'body.webp') as body:
            self.assertEqual(sheet.size, (15*98, 9*98))
            for row, (source, target) in enumerate(itertools.product((309,417,327),(489,507,0))):
                for frame in range(15):
                    x,y,w,h = rects[row*15+frame]
                    image = sheet.crop((frame*98,row*98,(frame+1)*98,(row+1)*98))
                    a = np.asarray(image)[:,:,3]
                    self.assertGreater(a.max(), 240)
                    self.assertTrue(-24 <= x < x+w <= 264 and -24 <= y < y+h <= 264)
                    stats=cv2.connectedComponentsWithStats((a>110).astype(np.uint8))[2][1:,-1]
                    self.assertLess(sum(sorted(stats)[:-1]), 6)
                    if frame in (0,14):
                        key = source if frame==0 else target
                        left,top = key%24*240, key//24*240
                        canonical = body.crop((left,top,left+240,top+240))
                        expected = canonical.crop((x,y,x+w,y+h)).resize((98,98),Image.Resampling.LANCZOS)
                        # Ignore invisible RGB discarded by the lossless WebP encoder.
                        np.testing.assert_array_equal(np.asarray(image.convert('RGBa')), np.asarray(expected.convert('RGBa')))

    def test_landing_joint_tracks_keep_tail_bends_and_head_attachment(self):
        spec = importlib.util.spec_from_file_location('landing', ROOT/'tools/dragon/landing.py')
        landing = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(landing)
        with Image.open(pack.OUT/'body.webp') as body:
            landing.atlas = body
            parts = {key: landing.prep(key) for key in landing.R}
        for src in landing.SOURCES:
            for dst in landing.TARGETS:
                last_tip = None
                for t in np.linspace(0,1,landing.FRAMES):
                    bones = landing.skeleton(parts[src],parts[dst],landing.smooth(t))
                    self.assertTrue(all(np.isfinite(chain).all() for chain in bones.values()))
                    # The horn roots travel with her skull; the entire tail
                    # keeps a continuous sequence of bounded, finite bends.
                    head = bones['head'][4]
                    for horn in ('gold','lilac'):
                        self.assertLess(np.linalg.norm(bones[horn][0] - head)*.625, 41)
                    tail = bones['tail']
                    links = np.diff(tail,axis=0)
                    self.assertGreater(np.linalg.norm(links,axis=1).min(), 2)
                    angle = np.unwrap(np.arctan2(links[:,1],links[:,0]))
                    self.assertLess(np.abs(np.diff(angle)).max(), np.deg2rad(128))
                    if last_tip is not None:
                        self.assertLess(np.linalg.norm(tail[-1]-last_tip)*.625, 28)
                    last_tip = tail[-1]

    def test_twenty_whole_bodies_with_distinct_lower_silhouettes(self):
        self.assertEqual(len(self.keys),20)
        silhouettes=[]
        for im in self.keys:
            a=np.array(im)[:,:,3]>128
            self.assertFalse(a[:8].any() or a[-8:].any() or a[:,:8].any() or a[:,-8:].any(), 'clipped art')
            silhouettes.append(a[145:])
        for i,a in enumerate(silhouettes):
            for j,b in enumerate(silhouettes[:i]):
                difference=np.logical_xor(a,b).sum()/np.logical_or(a,b).sum()
                self.assertGreater(difference,0.16,f'near-duplicate lower bodies {i}, {j}')
                reflected=np.logical_xor(a,b[:,::-1]).sum()/np.logical_or(a,b[:,::-1]).sum()
                self.assertGreater(reflected,0.16,f'mirrored lower bodies {i}, {j}')

    def test_automatic_head_registration_matches_hand_measured_views(self):
        spec=importlib.util.spec_from_file_location('registration',ROOT/'tools/dragon/registration.py')
        registration=importlib.util.module_from_spec(spec);spec.loader.exec_module(registration)
        for key,m in zip(self.keys,self.meta):
            detected=registration.eyes(np.array(key))
            self.assertLess(np.linalg.norm(detected-np.array(m['eyes']),axis=1).max(),2,m['name'])

    def test_face_registration_lands_on_own_eyes_and_mouth(self):
        for key,m in zip(self.keys,self.meta):
            rgba=np.array(key)
            for x,y in m['eyes']:
                x,y=round(x),round(y)
                eye=rgba[y-2:y+3,x-2:x+3,:3]
                self.assertLess(eye[:,:,1].min(),115,m['name']+' eye registration misses')
            x,y=m['mouth'];x,y=round(x),round(y)
            # Every face feature sits on opaque skin, including near-profile views.
            self.assertGreater(int(rgba[y,x,3]),240,m['name']+' mouth outside face')
            self.assertLess(abs(x-np.mean(np.array(m['eyes'])[:,0])),25)

    def test_native_patch_gutters_and_no_op_rest(self):
        self.assertEqual(self.faces.shape,(4080,800,4))
        for i in range(480):
            cell=self.faces[i//8*68:i//8*68+68,i%8*100:i%8*100+100]
            self.assertFalse(cell[:2,:,3].any() or cell[-2:,:,3].any() or cell[:,:2,3].any() or cell[:,-2:,3].any())
            if i%24==0:
                self.assertFalse(cell[:,:,3].any(),'closed, unblinking rest should show the untouched body face')
            else:
                self.assertTrue(cell[:,:,3].any(),'missing facial patch')

    def test_native_features_change_without_painting_the_entire_face(self):
        for i in range(20):
            cell=self.faces[i*3*68:i*3*68+68,2*100:3*100]
            self.assertGreater((cell[:,:,3]>128).sum(),20)
            self.assertLess((cell[:,:,3]>128).sum(),1200,'patch is an opaque face sticker')

    def test_every_moving_frame_has_bounded_native_mouth_registration(self):
        anchors=json.loads((pack.ART/'travel-registration.json').read_text())
        self.assertEqual(len(anchors),20)
        with Image.open(pack.OUT/'travel.webp') as im:
            self.assertEqual(im.size,(768,6120))
            a=np.array(im)
        for i,row in enumerate(anchors):
            self.assertEqual(len(row),17)
            strip=np.array(Image.open(pack.ART/'transitions'/(self.meta[i]['name']+'.webp')))
            for f,(x,y) in enumerate(row):
                alpha=strip[:,f*300:(f+1)*300,3]
                self.assertLessEqual(max(alpha[0].max(),alpha[-1].max(),alpha[:,0].max(),alpha[:,-1].max()),180,'moving frame clips its cell')
                self.assertTrue(0<=x and x+24<=150 and 0<=y and y+18<=150)
                cx,cy=round((x+12)*2),round((y+9)*2)
                self.assertGreater(int(strip[cy,f*300+cx,3]),180,'mouth on transparent pixels')
                rest=(i*17+f)*8
                self.assertFalse(a[rest//16*36:rest//16*36+36,rest%16*48:rest%16*48+48,3].any())
            for f in range(1,16):
                # A lone jump away from both neighbours puts the patch on a cheek while the drawn smile stays.
                away=[np.hypot(row[f][0]-row[g][0],row[f][1]-row[g][1]) for g in (f-1,f+1)]
                self.assertLessEqual(min(away),8,'%s frame %d mouth leaves the face'%(self.meta[i]['name'],f))

    def test_registered_transition_endpoints_and_texture_budget(self):
        old=Image.open(pack.ART/'legacy-body.webp')
        neutral=np.array(old.crop((1500,6000,1800,6300)))
        for key,m in zip(self.keys,self.meta):
            strip=Image.open(pack.ART/'transitions'/(m['name']+'.webp'))
            self.assertEqual(strip.size,(5100,300))
            def visible(a):
                a=a.copy(); a[a[:,:,3]==0,:3]=0; return a
            np.testing.assert_array_equal(visible(np.array(strip.crop((0,0,300,300)))),visible(neutral))
            np.testing.assert_array_equal(visible(np.array(strip.crop((4800,0,5100,300)))),visible(np.array(key)))
        with Image.open(pack.OUT/'body.webp') as body:
            self.assertLessEqual(max(body.size),16384)
            def rgba(path):
                with Image.open(path) as image:return image.width*image.height*4
            # AFK art binds only while an idle scene plays, and the Sheet-B turn only while assistant.sheet_b_turn or `tools/anim-debug sheet-b-turn` needs it.
            resident=sum(rgba(path) for path in [*pack.OUT.glob('*.webp'),pack.OUT/'heart.png'] if not path.name.startswith(('afk','turn-sheet')))
            self.assertLess(resident,170*1024*1024)
            scenes=[{'afk.webp'},{'afk-closeup-motion.webp'},{'afk-closeup-motion.webp','afk-bust-motion.webp'}]
            self.assertLess(max(sum(rgba(pack.OUT/name) for name in scene) for scene in scenes),200*1024*1024)

if __name__=='__main__': unittest.main()
