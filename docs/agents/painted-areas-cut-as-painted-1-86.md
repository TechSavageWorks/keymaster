# Painted areas cut as painted (1.86)

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## Painted areas cut as painted (1.86)

The owner, brushing the arm with the book at Balanced (Fill, 1000%): "it's slicing through the shoulderpad instead of cutting whats actually highlighted". The selection was right; `limbEndPick` replaced the sleeve's outline under the capelet with a flat ring, and that plane's ring wrapped the capelet's lower edge with the arm, so the piece took 430 mm² of capelet. Now `pickMesh` never runs `limbEndPick` for a painted pick (`req.painted`): what is brushed is what is cut, with only the slice's smoothing (seams pinned). And for clicked picks a candidate ring must lie on the picked surface (at least 60% of its points' nearest vertices touch a picked triangle), so a plane whose ring runs through a pad or a cape beside the limb is passed over. Checked on the page with the real renderer: the same brushed arm, sleeve, cuff, hand and book, leaves 21 mm² outside the paint (the rim's smoothing), was 430; clicked sleeves on Rhinehardt still end flat.
