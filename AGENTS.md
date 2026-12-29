# Keymaster

A native Windows program that cuts 3D models and sculpts into parts and adds keys (pegs, dowels, magnet pockets) so the parts line up when glued. Users are artists and hobbyists, not engineers. The bar is "feels like a polished tool," not "technically works."

Version 2 replaced a browser app of the same name in December 2026, at the owner's request. Don't bring its rules or code back from the history.

Read [DEVELOPMENT_HANDOFF.md](DEVELOPMENT_HANDOFF.md) next, then [docs/REPOSITORY_STANDARDS.md](docs/REPOSITORY_STANDARDS.md). Where this file differs from the standard, this file wins. Keep it under 16,000 characters; longer rules go in [docs/agents/](docs/agents/README.md).

## Layout

- `crates/core` (`keymaster-core`): all geometry, no interface. `mesh` (triangles, welding, health), `bvh` (rays, inside tests), `cut` (splitting along a field), `cap` (filling cut faces), `recess` (letting a part in where its edge would be thin), `pocket` (the same on flat joints, with a floor of one depth), `inlay` (making a solid part of a painted surface), `seat` (making overlapping blocks fit), `joints` (placing, checking and building keys), `chips` (spikes and flecks a cut leaves), `slide` (whether parts can be pulled apart, and cutting them so they can), `shape` (changing a cut face and its keys after the cut), `laid` (both faces laid open), `flatten` (trimming the bottom), `rails` (small keys for narrow contacts), `hinge` (joints that move, [rule 4](docs/agents/rules/001-010.md#rule-4)), `plug` (one key in the cut's own outline), `select` (limbs, painting, outlines), `areas` (dividing the surface where it folds), `gaps` (spots missed while painting), `layout` (where parts stand when the view is spread), `parts` (finding arms, heads and tails by themselves), `picks` (what a click with Part takes: joints and areas in one list), `shells` (which closed shells touch), `repair`, `solid` (booleans through `manifold-rust`, closing cuts again), `thin` (walls too thin to print), `fit` (printers), `io` (STL, OBJ, 3MF, ZIP), `gltf` (GLB), `color` (one color a triangle).
- `crates/app` (`Keymaster.exe`): egui on wgpu, Direct3D 12 on Windows. `app` (state and actions), `panels` (everything around the 3D view), `viewport` (3D view, handles, mouse), `render` and `scene.wgsl`, `model` (background jobs), `natural` (the Part tool), `folds` (Fill), `tug` (dragging the seam), `several` (cutting off areas that don't touch, each planned by itself), `thinview` (Thin spots), `joint` (Edit a joint), `flatten` (Flatten bottom), `ink` (Color), `theme`, `update`, `script`.
- `scripts/make_icon.py` draws the icon; `logo` in `panels.rs` draws the same mark. `scripts/third_party.py` writes `docs/THIRD_PARTY.md`; run it when `Cargo.lock` changes.
- `index.html` and `CNAME`: the download page at keymaster.techsavage3d.com, served by GitHub Pages from the root of `main`.

## Commands

```sh
cargo test -p keymaster-core
cargo test -p keymaster
cargo build --release -p keymaster
cargo run --release -p keymaster-core --example sample -- dragon.stl 150 260
cargo run --release -p keymaster-core --example speed
cargo run --release -p keymaster-core --example parts -- model.stl   # parts found; PICTURES=<dir> draws them
cargo run --release -p keymaster-core --example apart -- model.stl   # cuts all of them off and checks the pieces
cargo run --release -p keymaster-core --example leftover -- model.stl   # places a leftover piece no longer offers
target/release/Keymaster dragon.stl --script steps.txt   # steps, a real mouse and screenshots, see script.rs
target/release/Keymaster --review out model.stl random:7:3   # every kind of cut, measured and drawn, see review.rs
scripts/check-root.sh
```

The app also builds and runs on Linux (with `xvfb-run` when there is no screen), which is handy for screenshots. Windows is the only platform that ships.

## Rules that must not break

1. **Every exported part is a closed, correctly oriented solid.** Any change to cutting, capping, keys or repair needs a test that checks `health().closed()` and positive volume, plus volume conservation where it applies.
2. **Units are millimeters** everywhere. Gaps are per side.
3. **Models never leave the computer.** The only network use is the update check and download from this repository's releases.
4. **Nothing is downloaded, installed or restarted without a press.**
5. **Geometry never runs on the interface thread.** Use `App::work` for jobs and `Previewer` for previews. Both turn a panic into a message, so a bug never costs someone their session.
6. **Never commit model files.** They are usually someone else's work. Make shapes in code.
7. **Showing a value must not change it.** egui rounds values in sliders and number boxes; compare against `ROUNDING` before treating it as an edit, or the preview is worked out again on every frame.

## How a cut works

A cut is a number at every vertex (a field): the seam is where it crosses zero, and `chosen` can limit it to one seam. `cut` splits the crossing triangles, links the new points into rings, and fills each ring once so both parts share exactly the same face. A plane gives a flat field; painted areas give a smoothed one (`seam_field`), whose face is lifted to follow the seam. The cut has to take what is painted: `held` adds vertices to strips that have none of their own, and `level` only allows a flat face that keeps to the paint.

Many models are dozens of closed shells pushed into each other. A flat cut at one spot takes every ring in that cross section (`rings_at`), and `Gather` then joins pieces that touch, firmest contact first, never across the cut. `Reach` says how shells the cut misses pick a side. Never hand them out by distance alone: that once gave a hand the robot's legs.

`parts::Natural` finds what a click means. It fills the model with cells, follows lines from every tip to the thickest spot, and keeps the narrow places the model gets larger past. Each is squared up, mirrored where the model is symmetric, and tried with a real cut before it is offered. What stands on the model inside a crease (`feet`) comes off flush at its foot. Pieces inherit the joints as `Place`s, so a leftover is never judged on its own. A change there needs the `parts`, `apart` and `leftover` examples on smooth and blocky models, by eye.

`picks::Picks` is what the Part tool offers. It lists the joints of `Natural`, cut flat, and the areas of `Areas`, cut round their fold, small to large. An area brings what hangs on it (`with_ends`) and the shells it touches, and where both say the same the better cut stands. Behind a faint fold, or where much of its border runs over open corners (`Pick::half`), a click takes the joint round it first, so a face brings its head and a shoulder its arm. A change there needs the click pictures on many models, by eye, and a real cut of what is new.

`areas::Areas` divides the surface into small patches with borders in the folds, then joins them, least firm border first, into a tree. `divide(level)` picks the areas for Fill. A leftover takes its areas over (`came_from`), so a cut changes nothing about the other parts. An edge that is finely rounded turns a little at every step; `sharpened` ends areas there too, and pipes and domes must stay whole. Judge a change there by eye, on sculpted and blocky models. `cut_painted` cuts every ring of the painted area, leaving crumbs with their neighbor, and `cap::hold_inside` keeps the curved face inside the model, between the surfaces of both pieces. `cap::fitted` prefers the plainest face that fits: level, with a few slopes to where the seam leaves that level. `slants` allows a small wall where only a few spots lie off the level. `cap::unrest` measures lumps and tears, `cap::worst_spot` the worst one. Closed parts and right volumes say nothing about them, so check it, and look at both parts, after a change there.

`gaps::notches` finds whole faces the paint left out: a minimum cut over the smallest faces, so filling makes the seam shorter, and what lies along the whole edge of the paint stays out. Only the last strip of a face that is nearly all painted may make it longer, where it ends in sharp edges. A change there needs large areas as paint on many models, and a look at everything it adds.

What is painted, the yellow line and the real cut must agree (owner's rule, 2026-12-26). Painted hairlines nobody can see would lead the seam astray, so `without_slivers` drops them first. `Plan::edge` says where the cut leaves the paint, and the view paints that.

`recess` and `seat` work on finished `Pieces`, before the keys are placed. `recess` puts a wall and a new floor in both parts, `CutFace::fill` closes the room between them again, and keys start from the floor. A recess is one depth all round (`dig`, `even`); only a thin edge without room for that gets a partial one. Measure edges in the solid (`angles`), never from the normals of triangles beside a seam: many are needles that point anywhere, and that once warped the floor. Keys between the same two parts all point one way, or the parts can't go together.

Parts have to come off each other along a straight line (owner's rule, 2026-12-27). `slide::Pair` sends rays from spots on one part through the other; `Way::free` says whether what catches matters. `cut` keeps the plain face if that will do, else asks `cap::along` for a face that is a height over the plane across one direction (`tapered` where the seam itself runs that way), and `aim` turns the keys to it. A painted part stays one part unless the person presses the button for two (owner's rule, 2026-12-28; `Settings::two`): if no direction works, `eased` takes the one with least in the way and leaves just what is caught on the body (`Cut::stays`), and `divided` leaves a small bit behind (`Cut::less`). Only with `two` does it split the paint along folds with a minimum cut and cut the halves in turn (`in_turn`). `Plan::fit` carries the outcome to the line above Cut. Anything that shapes the parts later (`seat`, `recess`) must be checked again. A change there needs a part that wraps round something, on blocky and sculpted models, with keys, by eye.

Flat joints sink in too (owner's rule, 2026-12-28): where `recess` has nothing to do, `pocket` lets the end of the part into the other one. It works on a grid over the face: spots with too little below or beside them are left out with a smooth line round them, the largest area left is one hole with a level floor, and the part gets a plug of that shape, smaller by the gap. A face that isn't level is leveled first, or paper-thin rims stay. It has to follow half the seam (`ROUND`), so a cut across a limb or a pipe gets none. `model::at_joint` moves a joint's flat cut to the fold beside it when only that gives a pocket. A change there needs pictures of both parts, with keys, on blocky and sculpted models.

No part may keep spikes or flecks from a cut (owner's rule, 2026-12-28). `chips::clear` runs once, when Cut is pressed (`cleaned`). It fills both parts with cells round the rim and finds what a ball as thick as the thinnest wall can't reach, though it could in the whole model. That goes to the neighbor if it gets sturdy there and still slides, else it is taken off if tiny; an even thin edge (`EVEN`) stays whole, since bites in it look worse; `Pieces::mends` closes the place when parts are joined. Take it off with plain blocks only: shapes of cells leave a rough surface. A change there needs pictures of both parts on blocky and sculpted models, in resin and filament. A cut is refused as a skin (`peeled`) only below twice the thinnest wall.

Work out what the person means instead of refusing (owner's rule, 2026-12-28). `model::solved` runs when a painted cut doesn't work: small spots that were missed come along, and what is only a surface goes into the model as a solid part (`inlay`: straight down to a level floor below its lowest spot). A message is only for what can't be solved, in two short lines, with one button that does what it says. A change there needs painted panels on many models, with pictures of both parts.

`joints::place` finds the roomiest spots on each face, `check_all` measures the wall around each key, and `build` carves the keys with exact booleans. It also returns a `Seam` per face; parts carry these so `solid::rejoin` can close the cut. It fills key gaps before the parts meet, because booleans on two faces that agree only up to rounding go wrong. See [rule 6](docs/agents/rules/001-010.md#rule-6) before turning a cut face.

Two parts that got no key get a rail (`rails`), so small parts line up too. An ordinary key wants its wall inside the cut face; `rails::Map` measures the solid itself, column by column, so a slot may use what lies beside the face, and the rail may reach past it only where both parts are closer than `COVER`, or it shows. The slot goes into the part with more room (`Joint::flip`), so ask `Joint::swapped`, never `Settings::swap`, whose peg it is. A change there needs rails slid out of their slots on many models (`tests/rails.rs`).

Seams dragged on the model and keys shaped like the cut: see [rule 3](docs/agents/rules/001-010.md#rule-3).

A joint can be changed by hand after the cut, and the other part follows (owner's rule, 2026-12-28): see [rule 1](docs/agents/rules/001-010.md#rule-1).

The part being worked on never moves on screen when something is cut off (owner's rule, 2026-12-27). `layout::Layout` moves the smaller pieces clear of it and of each other, and what stood somewhere before stays there. `Part::spread` is only for the view, never for export.

New parts get the old ones' colors with `Part::of`; coloring isn't selecting: see [rule 5](docs/agents/rules/001-010.md#rule-5).

`thin::thin` marks walls, not every thin place: detail low on something solid and tips are left out, or the red says nothing. Each wall has an `Across`, the two sides it was measured between, which the view must show.

## Interface

- Build everything from `theme.rs`, in light and dark. No bare default dialogs. Plain words, never internal names.
- The Cut button and the line above it are always visible, and that line always says what will happen or why it can't.
- Show what a click will do before it is done, and show it when a held key changes that (owner's rule, 2026-12-26). `tag` at the pointer says it in words, stripes on the model show it.
- `viewport::explain` explains a painted cut: an arrow for the way off, red rings where it gets stuck, keys in violet, a legend.
- One look for updates: `update_card` in `panels.rs` draws the notice and the settings card.
- When the interface changes, retake the affected screenshots in `docs/images/` in the same pull request, with the sample dragon.

## Versions and releases

- The version is in `Cargo.toml` (`[workspace.package]`). Bump it when the program changes, not for documentation.
- To release: merge, write `docs/releases/v<version>.md`, run **Actions > Release** with the version. It builds, signs, checks the signature, runs the signed program and publishes. Unsigned builds are never published and releases are never replaced. See [docs/CODE_SIGNING.md](docs/CODE_SIGNING.md).
- **Publish when ready** (owner's standing yes, 2026-12-24): once the checks pass, merge, sign and publish without asking, then tell the owner.
- The app finds updates through `/releases/latest`, so the asset must stay named `Keymaster.exe`.

## Working with the owner

- One focused change per pull request, with tests. Merge when the checks are green, unless the change publishes something.
- Mark what the owner must do with **⚠️ ACTION NEEDED: …** and a verified release with **🚀 PUBLISHED: Keymaster X.Y.Z is live**. Use neither for anything else.
- Follow the [shared handoff standard](https://github.com/TechSavageWorks/.github/blob/main/docs/CROSS_AGENT_HANDOFF.md) for cloud agents: small pushed checkpoints, real test results, one writer per branch.
- `.github/workflows/delete-merged-branches.yml` deletes merged branches; never ask the owner to.
