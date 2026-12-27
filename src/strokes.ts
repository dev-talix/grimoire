// Stroke attributes shared by every glyph. Kept apart from glyphs.ts so a shape file imports them
// without pulling in the glyph registry.
export interface GlyphStyle {
  color: string;
  stroke: number;
  /** Drawn large enough for fine detail like fur to show. */
  detail: boolean;
  /** Fills an outline shape's body with its color instead of tinting it. */
  solid?: boolean;
}

export const filled = (s: GlyphStyle) => `fill="${s.color}" fill-opacity="${s.solid ? 1 : 0.12}"`;

export const outlined = (s: GlyphStyle) =>
  `stroke="${s.color}" stroke-width="${s.stroke}" vector-effect="non-scaling-stroke" stroke-linecap="round" stroke-linejoin="round" ${filled(s)}`;

export const lineOnly = (s: GlyphStyle, opacity = 1) =>
  `stroke="${s.color}" stroke-opacity="${opacity}" stroke-width="${s.stroke}" vector-effect="non-scaling-stroke" stroke-linecap="round" stroke-linejoin="round" fill="none"`;
