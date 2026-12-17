# Agent rules index

The detailed rules that used to live in [`AGENTS.md`](../../AGENTS.md), moved word for word on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole (at most 16,000 characters). Nothing was deleted and these rules still apply. Before you change a feature, search this folder for the feature, file or function you are touching and read what it says.

## Adding a rule

Give a new rule the next free number (rule 1 if `rules/` does not exist yet), put its full text in `rules/` (ten rules per file: `001-010.md`, `011-020.md` ..., each rule headed by `<a id="rule-N"></a>` and `## Rule N: <title>`) and add its line under "Numbered rules" below, in the same pull request. Numbers never change or get reused. To change a moved section, edit its file here. Add a short line to `AGENTS.md` only when every change needs the rule; CI fails when `AGENTS.md` grows past 16,000 characters (`docs/REPOSITORY_STANDARDS.md` section 5).

## Sections still in AGENTS.md

- [Standing release rules](../../AGENTS.md#standing-release-rules)
- [Layout](../../AGENTS.md#layout)
- [Commands](../../AGENTS.md#commands)
- [Rules that must not break](../../AGENTS.md#rules-that-must-not-break)
- [How the cut works (read before touching `cutMesh`)](../../AGENTS.md#how-the-cut-works-read-before-touching-cutmesh)
- [Versions](../../AGENTS.md#versions)
- [Repository standards](../../AGENTS.md#repository-standards)
- [Cloud agent handoffs](../../AGENTS.md#cloud-agent-handoffs)
- [Working style](../../AGENTS.md#working-style)

## Numbered rules

None yet.

## Moved sections

- [Plugs](plugs.md)
- [Repair](repair.md)
- [Cuts that print and go together](cuts-that-print-and-go-together.md)
- [Sunk cut faces](sunk-cut-faces.md)
- [Painted selections](painted-selections.md)
- [Lines drawn by hand](lines-drawn-by-hand.md)
- [Shapes](shapes.md)
- [Booleans](booleans.md)
- [Sculpt](sculpt.md)
- [Projects, 3MF and the assembly sheet](projects-3mf-and-the-assembly-sheet.md)
- [Reduce detail](reduce-detail.md)
- [Engraved joint numbers](engraved-joint-numbers.md)
- [Inlay cut](inlay-cut.md)
- [Cut across the view](cut-across-the-view.md)
- [Moving a line, and a flat cut in its place](moving-a-line-and-a-flat-cut-in-its-place.md)
- [Seam editing](seam-editing.md)
- [Split to fit the bed](split-to-fit-the-bed.md)
- [Cut suggestions](cut-suggestions.md)
- [Form: the parts of a figure by thickness](form-the-parts-of-a-figure-by-thickness.md)
- [Parts: form and creases together](parts-form-and-creases-together.md)
- [Picks in the background](picks-in-the-background.md)
- [A stroke that wraps a cut round a part](a-stroke-that-wraps-a-cut-round-a-part.md)
- [Speed of finding parts and picking (1.66)](speed-of-finding-parts-and-picking-1-66.md)
- [Fill gaps, pieces pushed into another, one exploded view (1.67)](fill-gaps-pieces-pushed-into-another-one-exploded-view-1-67.md)
- [Keys at once, faster strokes, touching pieces as one (1.68)](keys-at-once-faster-strokes-touching-pieces-as-one-1-68.md)
- [Loose pieces in a pick, smooth cut lines, scaled meshes in the worker (1.69)](loose-pieces-in-a-pick-smooth-cut-lines-scaled-meshes-in-the.md)
- [Smoother region cuts, plugs on miniatures, unpinched regions, Parts | Sections (1.70)](smoother-region-cuts-plugs-on-miniatures-unpinched-regions-p.md)
- [Sliced cuts, the after-cut print check, kept picks (1.71)](sliced-cuts-the-after-cut-print-check-kept-picks-1-71.md)
- [Clear part boundaries kept, the brush while sizing, drawn points undone (1.72)](clear-part-boundaries-kept-the-brush-while-sizing-drawn-poin.md)
- [Opening 3MF and STEP, files read and repaired in the background (1.73)](opening-3mf-and-step-files-read-and-repaired-in-the-backgrou.md)
- [Model scale, sizes and turns like a 3D app; hard meets organic; Section size (1.74)](model-scale-sizes-and-turns-like-a-3d-app-hard-meets-organic.md)
- [Made objects told from sculpted ones, drawn lines sliced, Section size readable (1.75)](made-objects-told-from-sculpted-ones-drawn-lines-sliced-sect.md)
- [Strokes sliced along their plane, flat cuts in Split into parts (1.76)](strokes-sliced-along-their-plane-flat-cuts-in-split-into-par.md)
- [The slice pinned to the seam (1.77)](the-slice-pinned-to-the-seam-1-77.md)
- [A region's kind judged whole (1.78)](a-region-s-kind-judged-whole-1-78.md)
- [Parts rebuilt: 1.70's grouping, props carved out (1.79)](parts-rebuilt-1-70-s-grouping-props-carved-out-1-79.md)
- [Box select](box-select.md)
- [Split into parts](split-into-parts.md)
- [Surface regions](surface-regions.md)
- [Curved cuts along a border](curved-cuts-along-a-border.md)
- [Interface conventions](interface-conventions.md)
- [Made objects and the surface they own (1.80)](made-objects-and-the-surface-they-own-1-80.md)
- [A made object's pieces, wherever they lie; an outline that can't fail (1.81)](a-made-object-s-pieces-wherever-they-lie-an-outline-that-can.md)
- [Regions by shape, not size; a made object's strips (1.82)](regions-by-shape-not-size-a-made-object-s-strips-1-82.md)
- [Limbs: kept whole, ended flat at the joint; knife edges and Thinnest piece (1.83)](limbs-kept-whole-ended-flat-at-the-joint-knife-edges-and-thi.md)
- [One tool for picking; Parts and Sections (1.84)](one-tool-for-picking-parts-and-sections-1-84.md)
- [A made object's strips by their border; joints messages that count (1.85)](a-made-object-s-strips-by-their-border-joints-messages-that.md)
- [Painted areas cut as painted (1.86)](painted-areas-cut-as-painted-1-86.md)
- [Cut faces stepped into the other piece (1.87)](cut-faces-stepped-into-the-other-piece-1-87.md)
- [The plug from the cut's edge, tapered; Extra key; Rotate rings (1.88)](the-plug-from-the-cut-s-edge-tapered-extra-key-rotate-rings.md)
- [A plug on a plug, and what the taper looks like (1.89)](a-plug-on-a-plug-and-what-the-taper-looks-like-1-89.md)
- [The plug's end flat, drawn before the cut, only where a plug can be (1.90)](the-plug-s-end-flat-drawn-before-the-cut-only-where-a-plug-c.md)
- [Plugs on the book, and drawn while painting (1.91)](plugs-on-the-book-and-drawn-while-painting-1-91.md)
- [Plugs that fit and go together (1.92)](plugs-that-fit-and-go-together-1-92.md)
- [The seam first (1.93)](the-seam-first-1-93.md)
- [Block keys, and a held pick taken off in parts (1.94)](block-keys-and-a-held-pick-taken-off-in-parts-1-94.md)
- [A convex face under the block (1.95)](a-convex-face-under-the-block-1-95.md)
- [A joint on every line, an exploded view that assembles, regions kept through a cut (1.96)](a-joint-on-every-line-an-exploded-view-that-assembles-region.md)
- [A plug on the extruded end, keys that can't turn, a flat patch back to its face, the tool kept (1.97)](a-plug-on-the-extruded-end-keys-that-can-t-turn-a-flat-patch.md)
- [The extrusion can't turn either (1.98)](the-extrusion-can-t-turn-either-1-98.md)
- [A piece cut free is its own piece; no flat face without a key; the brush stays (1.99)](a-piece-cut-free-is-its-own-piece-no-flat-face-without-a-key.md)
