# Cut across the view

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## Cut across the view

modelsplitter's Line tool: **Cut across the view** in the suggestions panel (`setAcross`, `state.across.on`) arms the next drag on the canvas; the drag draws a dashed line in the cut colour over the view (`#acrossLine`, an SVG overlay) and letting go (`cutAcross`) sets the plane through the two rays from the eye through the line's ends (`raycaster.setFromCamera` for each, normal = their cross product), placed where the line's middle meets the model or at the model's middle brought onto the plane, through `placeFlatCut` with no focus, so every area the plane crosses is cut. A drag under 10 px is a click and does nothing. Esc stops; the hint says to turn the model and check the back.
