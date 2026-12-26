# Development handoff

- **Version:** 2.9.0: `cap::fitted` gives a cut the plainest face that fits (`Sheet`: a plane, or bent one way) and keeps the smooth one only where that stays inside the model better; `recess` uses it for its floor and judges edges over its own depth; `seam_moved` keeps seams on flat panels right on the paint (`paneled`, `large`, `beside`) and leaves sculpts alone; `Plan::edge` compares cut and paint, so the blue shows what really comes off (paint codes 6 to 8); patches of `Areas` end at creases (`CREASE`), large triangles don't smooth away the direction of slivers (`GRAIN`), and what doesn't stand apart goes with its neighbor (`sweep`); `Picks` never offers an area that only carries a larger limb; Wireframe (barycentric, in `scene.wgsl`); `Camera::orbit_round`. 2.8.0: Fill, Box, Lasso and Part show what a click does before it does it (`folds::Aim`, stripes in `scene.wgsl`, paint codes in `render::paint_all`); **Paint/Erase** switch that Shift flips; `Surface::held` adds vertices where a painted strip has none of its own, so the seam field can follow the paint, and smoothing may only move a seam so far; `parts::level` refuses a flat face that would give away paint; `Areas::on_piece` keeps the areas of the rest after a cut; scripts can drive a real mouse and held keys. 2.7.0: `recess` lets a part with thin edges into the body behind a steep wall (**Sturdy edges**, `CutFace::fill` is the room between both); `seat` makes overlapping blocks fit; `cap::hold_inside` knows which piece each surface belongs to and goes round folds; `select::Teeth` and `finer` take the saw teeth out of seams on fine models. 2.6.0: `Picks` puts the joints (`Natural`) and the folds (`Areas`) in one list for the Part tool, so a click takes a shield, a chest plate or an arm up to the shoulder; `select::seam_moved` shifts a seam (**Move seam**); a leftover piece no longer takes a joint whose cross section has more than doubled. 2.5.0: `Areas` divides the surface where it folds and Fill, Grow and Shrink use it; `gaps.rs` finds missed spots; all tools share one painted selection (`paint_shown`); `cap::hold_inside` keeps curved cut faces inside the model; `cut_painted` cuts every ring of a painted area. 2.4.0: `parts::feet` and `stands` find what stands on the model inside a crease; `Natural::first` picks what a click offers first; a drawn seam that is nearly flat gets a flat face on the model's own face (`parts::level`), and `Surface::seam_field` works with distances, so seams stay in creases; painting only a surface (`Plan::peel`) can't be cut. 2.3.0: the thinnest wall that prints (`Material::thinnest`), shown by Thin spots (`thin::thin`, `thinview.rs`) and checked for every planned cut (`thin::layer`); a nozzle size; keys up to 1.5 times as long as wide; joints that were closed loops are offered once something else is cut off (`Was::Loop`). 2.2.4: pieces keep the joints found on the model they were cut from (`Part::places`, `Natural::of_piece`; the `leftover` example checks it). 2.2.3: a clicked part stays in place until it is cut (`App::peek`), and keys are checked by their own outline, so slots fit narrow cuts. 2.2.2 keeps a waiting update from being deleted.
- **Approved by the owner:** publishing each version once its checks pass, and using the web address as a download page.
- **Settings:** `%APPDATA%\Keymaster` (eframe's storage). Updates: `%LOCALAPPDATA%\Keymaster\updates`.

## Checked

- `tests/shells.rs`: a toy robot of 16 blocks, clicked all over, painted and combined again.
- `parts` and `apart` on 19 shapes (public scans and sculpts, the dragon, two robots) and on five of the owner's models: every piece closed. PrusaSlicer 2.7 sliced 259 of 263 pieces for resin and 261 of 265 for filament; the rest were two crumbs, since fixed, two very large busts that ran out of memory, and two pieces about 1 mm wide.
- Nothing has been test printed yet. The resin and filament numbers in `joints.rs` come from printer makers' guides and our own judgment.
- On the owner's robot model the wrists (4.5 and 5.2 mm wide) get a key in resin. In filament they stay bare, since the smallest peg there needs more wall than they have.
- The thickness limits agree with seven well-made models the owner sent: walls of 0.8 mm and up in two filament robots, about 0.45 mm in a resin figure, gaps of 0.10 to 0.12 mm around resin keys, and keys one to three times as long as wide.
- Automatic cuts of 99 areas on eight public sculpts: all closed, 98 with a key. Three curved faces still come out of the model, by up to 0.8 mm. Key gaps measured on four of them: 0.15 to 0.21 mm where 0.15 was set, the most at corners.
- `tests/fit.rs`: recess, seat, seams without teeth, a face that goes round a deep slot.
- Curved cuts on six models, sculpted and blocky, 74 areas: the face stays inside the model on 63, up from 32 in 2.6.0; most of the rest are winding seams on one 500,000-triangle figure. With a recess, 18% of the part's edge is sharper than 45 degrees, down from 50% (39 cuts); all closed, and all went back together within 0.01% of the volume.
- After cutting one part off, the first click on the others takes the same part as before in 92 to 99% of the spots on eight models, up from 72% on the worst (seven cuts each, by `came_from`).
- Painted areas against what the cut takes, 7 models at Smooth 29: under 2.5% of the paint is on the wrong side on blocky and coarse models, where it was up to 45%, and up to 8% on fine sculpts, all of it rounding along the edge.
- 2.9.0, seams of 25 areas on four sculpts at Smooth 14: about as smooth as in 2.8.0. On a panel model the cut is 0.002 mm off the paint on average at Smooth 1 and 0.02 mm at Smooth 29, before 0.04 and 0.2. `apart` on five models: 102 pieces, all closed.
- First clicks of the Part tool: 259 different picks on 21 models, sculpted and blocky, judged by eye from pictures. About 9 of 10 were parts a person would want. The rest were mostly strips of a robe and eye sockets. Several of these models were also used while building it.
- Each of 109 areas a first click takes on 11 models, cut off with keys: 108 closed. The last was a flat panel, which is no longer offered.
- `tests/picks.rs`: what a click takes on made-up shapes, all of it cut off and closed. `tests/select.rs`: moved seams, areas, growing, gaps and painted cuts.
- Geometry tests: planes, limbs, curved seams, every key kind and shape, repair, file formats, damaged files, 60 random cuts.
- By script and mouse: all six tools on the sample dragon; plane cuts on the Stanford dragon (871,306 triangles), Stanford bunny and Utah teapot. Every part came out closed.
- `checks.yml` runs the real `Keymaster.exe` through `scripts/ci/smoke.txt` on Windows for every pull request.

See through draws only the nearest skin as glass, and the keys solid behind it. Section hides one side of a plane and fills the cut with the stencil buffer, so it works on any closed part without changing it. Each part remembers its keys (`Part::keys`) for both.

Speed on 4 cores with a million-triangle ball: repair 2.6 s, cut 0.3 s, keys 4.6 s. Reading the folds takes 2.6 s for 500,000 triangles and 5.5 s for 1.7 million, once per part, when Fill is first used.

## Known limits

- Small parts without a crease around their foot, such as an ear blended into a smooth sculpt, are only found when they have a neck. Wheels sunk into a boot are not found either; take those with Paint > Fill. Smooth cloth is hard too: on a robe the folds between strips look like borders of parts.
- At 0%, Fill can leave a few triangles out of a large flat side that was cut into very small triangles. **Fill gaps** or a higher **Area size** takes them.
- A joint is only offered when one cut takes something off. Feet and a shield that both touch the base close a loop, so the legs are offered after the base is cut off, not before.
- Thin spots looks for two faces of a wall, so thin wires and sharp edges are not marked. On models made of many overlapping layers it only judges the outside.
- The Part tool can miss joints without a narrow spot, such as thick hips and knees, and can offer a cut a person wouldn't, such as across a snout. The preview shows it first; **Right where I click** and **Plane** cover the rest.
- Carving keys melts overlapping shells together and fills the small gaps between them (`solid::without_pockets`, up to 3% of the part). A part that gets no key keeps its shells as they were, gaps included; **Merge shells** fills those.
- Finding the parts takes 0.5 to 5 s for most models on 4 cores, and about 30 s for 1.4 million triangles. It runs in the background.
- **Merge shells** is slow on very detailed models. So are keys and **Combine into one** on dense models made of many overlapping shells: about 15 s for a million triangles in 40 shells.
- Combining a model made of many shells melts them into one solid, so **Split loose** no longer finds them.
- Combining after a cut that ran exactly through a row of vertices can leave a film with no thickness inside. It changes nothing in print, but a later key may be refused there.
- `seat` leaves overlaps under 0.1 mm alone. Where a part is wrapped round another, the contact gets no key, and the part may have to be slid or bent into place; nothing warns about that yet.
- A recess is left out on flat faces, on faces with a hole, and where its wall would come out of the model.
- Painting a nearly flat patch gives a piece with no thickness; the app says so and refuses.
- 3MF colors and materials are not kept.
- Up to 2.2.1, every start of the app deleted `updates\Keymaster-new.exe` after five seconds, even while another window was waiting to install it, or when it had just been downloaded. Since 2.2.2 the checked update is kept in memory and installed from there. Those older copies can still update: open one window, wait ten seconds, then download.
- The updater accepts any signature Windows trusts, together with GitHub's digest; it does not pin the signer.
- egui 0.38 needs the icon font not to clash with Inter's own private glyphs, so those were removed from `crates/app/assets/fonts`.

## Why these choices

Rust with egui and wgpu gives one signed file with no runtime to install, Direct3D 12 for dense sculpts, and geometry that can be tested without a window. `manifold-rust` makes the booleans for keys; plain cuts use our own code because it keeps every triangle the cut doesn't touch.
