# Moving a line, and a flat cut in its place

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## Moving a line, and a flat cut in its place

modelsplitter's "Lower the cut line" and "Flat plane replaces the seam". **Move the line In / Out by N mm** under a pick (`movePick`): the area the pick bounds (`pickSelection`: the paint, the picked regions' triangles, or the smaller side of the lines through `loopSelection`) is shrunk or grown by that much (`shrinkSelection` / `growSelection`) and its new outline picked as drawn lines, so keys, plug, sinking and the checks follow; a painted pick keeps painting with the moved selection. **Flat cut here** (`flatFromPick`) puts the cut plane through the first line's best-fit plane (`loopFrame`, now exported) and focuses the flat cut on the area the line bounds, saying how far the line strays from flat.
