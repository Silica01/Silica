// SPDX-License-Identifier: GPL-3.0-or-later
// fd46520032208bed with the dark screen edges left out (SILICA_DARK_EDGES=0). The last pass looks its brightness up in
// this grid by the colour without them; with them in here alone, blocks of the grid's size show in the sky.
#define NO_DARK_EDGES
#include "fd46520032208bed.compute.hlsl"
