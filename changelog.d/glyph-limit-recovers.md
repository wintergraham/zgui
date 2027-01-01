---
section: fixed
---
- **Words no longer go missing once the atlas lists its most glyphs** (zgx-gpu): "more than 8192 glyphs in a frame". The limit counted the glyphs kept from earlier frames too, and one refused stayed missing from its text. The frame is drawn again after giving back what no text shows, and the limit is four times as high.
- **A frame the renderer drew with less no longer says "Something went wrong"** (zgx-desktop): it is logged, as in release builds.
