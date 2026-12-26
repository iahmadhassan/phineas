# UI principles

**Status: no UI exists.** Work on it starts only after the ablation experiment
has a result. These rules will apply then.

The view is a scientific instrument. Its job is to let someone read a value
correctly and check it.

1. **Colour always encodes data.** If a colour does not stand for a value or a
   category, remove it.
2. **The legend is always visible,** with units and the range shown.
3. **Palettes are colour-blind safe.** Use a sequential palette for magnitudes,
   and a diverging one centred on zero for signed values. Never use a rainbow
   palette.
4. **A 2D heatmap sits alongside the 3D view.** 3D hides points and distorts
   comparisons, so everything shown in 3D must also be readable in 2D.
5. **Clicking gives exact values:** layer, neuron index, value, uncertainty and
   the result file it came from.
6. **No decorative effects.** No glow, particles, idle animation or invented
   connections between neurons.
7. **Position is explained.** The view says what each axis means. If a layout is
   arbitrary, it says that too.
8. **Uncertainty and controls are shown with the effect,** never hidden behind
   an extra click.
