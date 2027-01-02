//! What differs between games, as far as it can be seen in their shapes.

use crate::Middle;

/// How a block with several looks takes one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The upper bits of the place itself.
    Place,
    /// The next long of a random that starts at the place.
    Long,
    /// The same, but one of many parts takes the long after that.
    Later,
    /// The next number below the total of such a random.
    Below,
}

/// What a finished corner looks like in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Place, colour, picture, light.
    Plain,
    /// The same with a direction.
    Directed,
    /// One row for a face, which names a shape that all equal faces share. With `colours` the
    /// corners of a shape have their own, and a row says how solid its face is.
    Shared { colours: bool },
    /// Twenty bytes for a corner, in lists by pass and by where a face looks. Every corner is lit by
    /// its own place.
    Packed(Packing),
}

/// What the twenty bytes of a corner say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packing {
    /// A place has sixteen bits in every direction, and its shade is already in its colour. A face
    /// is turned so that it bends along its light.
    Short,
    /// Twenty bits, pictures end a little before their edge, and the shade is apart in the last byte
    /// of the colour. Faces are turned as well, and models have no colour and light of their own.
    Apart,
    /// The same bits, with the shade in the colour.
    Long,
    /// The same with light in the middle of its step.
    Middle,
}

impl Packing {
    /// The two that turn faces also count colours and places in the same order, and for them a top
    /// of a fluid looks straight up unless it flows.
    pub fn turns(self) -> bool {
        matches!(self, Self::Short | Self::Apart)
    }
}

impl Layout {
    pub fn turns(self) -> bool {
        matches!(self, Self::Packed(packing) if packing.turns())
    }
}

/// The order of the multiplications, which decides the last bit of a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    /// The colour in the picture times light and tint, which are multiplied first.
    Painted,
    /// All three as parts of one.
    Unit,
    /// The colour stays a whole number until the end.
    Whole,
    /// Tint and light are taken one after the other, and each time a whole number is left.
    Steps,
    /// Light and tint stay apart.
    Apart,
}

/// How four lights become one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    /// A dark corner counts like the middle.
    Dark,
    /// The same, and a corner without sky takes the sky of the middle. A middle with hardly any light changes nothing.
    Sky,
    /// A dark corner counts like the darkest of the others. What glows by itself counts as full light.
    Least,
    /// The same for the sky and for blocks apart. What glows has the full light of blocks only.
    Each,
    /// Every corner has at least the light of the darkest one that lets light through.
    Open,
}

/// Where the direction of a face comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Directions {
    /// The side that its model names.
    Side,
    /// What its model keeps for every corner.
    Model,
    /// Its corners, which also say from which side it is lit.
    Corners,
}

/// How the light comes to the corners of a face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lighting {
    /// From the blocks in front of the side that the face looks at.
    Faces,
    /// From all blocks around, by the place of the corner. Forge had two versions of it.
    Space { later: bool },
}

/// Whose own light counts when a block asks how bright a place is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glow {
    /// That of the block there for soft light, that of the asking block for flat light.
    Both,
    /// That of the block there.
    Place,
    /// That of the asking block.
    Asker,
}

/// The brightness of a face that looks nowhere straight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slopes {
    /// From every side it looks to, by how much it does.
    Parts,
    /// The same with the square of every part.
    Squares,
    /// Only from the side it looks to most.
    Side,
}

/// Where a fluid takes the heights of its corners from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corners {
    /// What is missing to a full block, averaged over the four blocks around a corner.
    Missing,
    /// The heights themselves, over the same four blocks.
    Around,
    /// The block itself, its two neighbours and the block between them.
    Between,
}

/// How the whole shapes of blocks count for a fluid.
#[derive(Clone, Copy, Debug)]
pub struct Shore {
    /// Still water whose top nobody can see has none.
    pub hides: bool,
    /// Only neighbours that the fluid can reach change its height.
    pub shaped: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct FluidRules {
    pub corners: Corners,
    /// Places are added in short numbers.
    pub short: bool,
    /// Pictures are measured in sixteenths.
    pub sixteenths: bool,
    /// The picture on top shrinks towards its middle by what its sprite says.
    pub shrinks: bool,
    /// A side takes the light of the block that it looks at.
    pub side_light: bool,
    /// Sides are seen by the same table as those of blocks.
    pub by_table: bool,
    /// The length of the flow is rounded to a short number.
    pub short_length: bool,
    /// The quarter turn is taken off before the angle becomes a short number.
    pub turned_first: bool,
    /// The middle of a turned picture is added before both parts of the turn are.
    pub sums_in_turn: bool,
    /// Angles are rounded to the nearest entry of the table.
    pub rounds_angles: bool,
    /// The order in which its walls are made.
    pub sides: [usize; 4],
    /// Below this length there is no flow.
    pub still: f64,
    /// A top is drawn even where it touches a full block.
    pub touching: bool,
    /// What holds a fluid never hides it, and what stands beside it does where it is sturdy.
    pub bare: bool,
    /// Blocks hide a fluid by their shapes together with that of the block that holds it.
    pub shore: Option<Shore>,
}

#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub pick: Pick,
    pub layout: Layout,
    pub colour: Colour,
    pub blend: Blend,
    /// All sides of one part come before the next part.
    pub parts_first: bool,
    pub lighting: Lighting,
    /// Whether a block has soft light is up to its first part, not to its whole model.
    pub first_part_decides: bool,
    /// Every part of a look says for itself whether it takes soft light.
    pub parts_decide: bool,
    /// Both corners behind a closed edge take the light of the first neighbour.
    pub first_corner: bool,
    /// An edge is closed by the block beside the face, not by the one in front of that.
    pub edge_beside: bool,
    /// A face inside its block has the light of that block in its middle, not of the one before it.
    pub own_middle: bool,
    pub directions: Directions,
    pub slopes: Slopes,
    /// Every corner of a face that fills only a part of its side has the light of its own place.
    pub light_by_corner: bool,
    /// A top or bottom that fills only a part of its block has the light of the whole side.
    pub even_tops: bool,
    /// Plants in soft light stand differently at every height, not only in every column.
    pub height_offset: bool,
    pub glow: Glow,
    pub middle: Middle,
    pub fluid: FluidRules,
}

impl Rules {
    pub(crate) fn shared(&self) -> bool {
        matches!(self.layout, Layout::Shared { .. })
    }

    pub const fn directed(pick: Pick, colour: Colour, fluid: FluidRules) -> Self {
        Self {
            pick,
            layout: Layout::Directed,
            colour,
            blend: Blend::Dark,
            parts_first: false,
            lighting: Lighting::Faces,
            first_part_decides: false,
            parts_decide: false,
            first_corner: true,
            edge_beside: false,
            own_middle: false,
            directions: Directions::Side,
            slopes: Slopes::Parts,
            light_by_corner: false,
            even_tops: false,
            height_offset: false,
            glow: Glow::Both,
            middle: Middle::Across,
            fluid,
        }
    }
}
