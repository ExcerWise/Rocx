use super::{Deserialize, Serialize};

/// Supported DrawingML preset shape gallery geometries (`ECMA-376 §20.1.10.56` `ST_ShapeType`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ShapePresetKind {
    /// Rectangle (`"rect"`, default).
    #[default]
    Rect = 0,
    /// Rounded rectangle (`"roundRect"`).
    RoundRect = 1,
    /// Ellipse (`"ellipse"`).
    Ellipse = 2,
    /// Isosceles triangle (`"triangle"`).
    Triangle = 3,
    /// Right triangle (`"rtTriangle"`).
    RtTriangle = 4,
    /// Diamond (`"diamond"`).
    Diamond = 5,
    /// Parallelogram (`"parallelogram"`).
    Parallelogram = 6,
    /// Trapezoid (`"trapezoid"`).
    Trapezoid = 7,
    /// Regular pentagon (`"pentagon"`).
    Pentagon = 8,
    /// Regular hexagon (`"hexagon"`).
    Hexagon = 9,
    /// Regular octagon (`"octagon"`).
    Octagon = 10,
    /// Cross / plus (`"plus"`).
    Plus = 11,
    /// Heart (`"heart"`).
    Heart = 12,
    /// Straight line (`"line"`).
    Line = 13,
    /// Right block arrow (`"rightArrow"`).
    RightArrow = 14,
    /// Left block arrow (`"leftArrow"`).
    LeftArrow = 15,
    /// Up block arrow (`"upArrow"`).
    UpArrow = 16,
    /// Down block arrow (`"downArrow"`).
    DownArrow = 17,
    /// Left-right block arrow (`"leftRightArrow"`).
    LeftRightArrow = 18,
    /// Up-down block arrow (`"upDownArrow"`).
    UpDownArrow = 19,
    /// Chevron (`"chevron"`).
    Chevron = 20,
    /// 5-pointed star (`"star5"`).
    Star5 = 21,
    /// Rectangular wedge callout (`"wedgeRectCallout"`).
    WedgeRectCallout = 22,
    /// Cloud callout (`"cloudCallout"`).
    CloudCallout = 23,
    /// Single-snipped-corner rectangle (`"snip1Rect"`).
    Snip1Rect = 24,
    /// Rounded-rectangle wedge callout (`"wedgeRoundRectCallout"`).
    WedgeRoundRectCallout = 25,
    /// Orthogonal elbow connector (`"bentConnector3"`).
    BentConnector3 = 26,
    /// Curved connector (`"curvedConnector3"`).
    CurvedConnector3 = 27,
    /// Two-same-side-snipped rectangle (`"snip2SameRect"`).
    Snip2SameRect = 28,
    /// Diagonal-snipped rectangle (`"snip2DiagRect"`).
    Snip2DiagRect = 29,
    /// Snip and round single-corner rectangle (`"snipRoundRect"`).
    SnipRoundRect = 30,
    /// Single-rounded-corner rectangle (`"round1Rect"`).
    Round1Rect = 31,
    /// Two-same-side-rounded rectangle (`"round2SameRect"`).
    Round2SameRect = 32,
    /// Diagonal-rounded rectangle (`"round2DiagRect"`).
    Round2DiagRect = 33,
    /// Regular heptagon (`"heptagon"`).
    Heptagon = 34,
    /// Regular decagon (`"decagon"`).
    Decagon = 35,
    /// Regular dodecagon (`"dodecagon"`).
    Dodecagon = 36,
    /// Pie wedge (`"pie"`).
    Pie = 37,
    /// Circular chord (`"chord"`).
    Chord = 38,
    /// Teardrop (`"teardrop"`).
    Teardrop = 39,
    /// Picture frame (`"frame"`).
    Frame = 40,
    /// Half frame (`"halfFrame"`).
    HalfFrame = 41,
    /// L-corner (`"corner"`).
    Corner = 42,
    /// Diagonal stripe (`"diagStripe"`).
    DiagStripe = 43,
    /// Plaque (`"plaque"`).
    Plaque = 44,
    /// Cylinder (`"can"`).
    Can = 45,
    /// 3D cube (`"cube"`).
    Cube = 46,
    /// Beveled rectangle (`"bevel"`).
    Bevel = 47,
    /// Donut (`"donut"`).
    Donut = 48,
    /// No-symbol / prohibition (`"noSmoking"`).
    NoSmoking = 49,
    /// Block arc (`"blockArc"`).
    BlockArc = 50,
    /// Folded corner (`"foldedCorner"`).
    FoldedCorner = 51,
    /// Smiley face (`"smileyFace"`).
    SmileyFace = 52,
    /// Lightning bolt (`"lightningBolt"`).
    LightningBolt = 53,
    /// Sun (`"sun"`).
    Sun = 54,
    /// Crescent moon (`"moon"`).
    Moon = 55,
    /// Cloud (`"cloud"`).
    Cloud = 56,
    /// Open arc (`"arc"`).
    Arc = 57,
    /// Left bracket (`"leftBracket"`).
    LeftBracket = 58,
    /// Right bracket (`"rightBracket"`).
    RightBracket = 59,
    /// Left brace (`"leftBrace"`).
    LeftBrace = 60,
    /// Right brace (`"rightBrace"`).
    RightBrace = 61,
    /// 4-way quad arrow (`"quadArrow"`).
    QuadArrow = 62,
    /// Left-right-up arrow (`"leftRightUpArrow"`).
    LeftRightUpArrow = 63,
    /// Bent right arrow (`"bentArrow"`).
    BentArrow = 64,
    /// U-turn arrow (`"uturnArrow"`).
    UturnArrow = 65,
    /// Left-up arrow (`"leftUpArrow"`).
    LeftUpArrow = 66,
    /// Bent up arrow (`"bentUpArrow"`).
    BentUpArrow = 67,
    /// Curved right arrow (`"curvedRightArrow"`).
    CurvedRightArrow = 68,
    /// Curved left arrow (`"curvedLeftArrow"`).
    CurvedLeftArrow = 69,
    /// Curved up arrow (`"curvedUpArrow"`).
    CurvedUpArrow = 70,
    /// Curved down arrow (`"curvedDownArrow"`).
    CurvedDownArrow = 71,
    /// Striped right arrow (`"stripedRightArrow"`).
    StripedRightArrow = 72,
    /// Notched right arrow (`"notchedRightArrow"`).
    NotchedRightArrow = 73,
    /// Pentagon home plate (`"homePlate"`).
    HomePlate = 74,
    /// Right arrow callout (`"rightArrowCallout"`).
    RightArrowCallout = 75,
    /// Left arrow callout (`"leftArrowCallout"`).
    LeftArrowCallout = 76,
    /// Up arrow callout (`"upArrowCallout"`).
    UpArrowCallout = 77,
    /// Down arrow callout (`"downArrowCallout"`).
    DownArrowCallout = 78,
    /// Circular arrow (`"circularArrow"`).
    CircularArrow = 79,
    /// Equation plus (`"mathPlus"`).
    MathPlus = 80,
    /// Equation minus (`"mathMinus"`).
    MathMinus = 81,
    /// Equation multiply (`"mathMultiply"`).
    MathMultiply = 82,
    /// Equation divide (`"mathDivide"`).
    MathDivide = 83,
    /// Equation equal (`"mathEqual"`).
    MathEqual = 84,
    /// Equation not equal (`"mathNotEqual"`).
    MathNotEqual = 85,
    /// Flowchart process (`"flowChartProcess"`).
    FlowChartProcess = 86,
    /// Flowchart alternate process (`"flowChartAlternateProcess"`).
    FlowChartAlternateProcess = 87,
    /// Flowchart decision (`"flowChartDecision"`).
    FlowChartDecision = 88,
    /// Flowchart data (`"flowChartInputOutput"`).
    FlowChartInputOutput = 89,
    /// Flowchart predefined process (`"flowChartPredefinedProcess"`).
    FlowChartPredefinedProcess = 90,
    /// Flowchart internal storage (`"flowChartInternalStorage"`).
    FlowChartInternalStorage = 91,
    /// Flowchart document (`"flowChartDocument"`).
    FlowChartDocument = 92,
    /// Flowchart multidocument (`"flowChartMultidocument"`).
    FlowChartMultidocument = 93,
    /// Flowchart terminator (`"flowChartTerminator"`).
    FlowChartTerminator = 94,
    /// Flowchart preparation (`"flowChartPreparation"`).
    FlowChartPreparation = 95,
    /// Flowchart manual input (`"flowChartManualInput"`).
    FlowChartManualInput = 96,
    /// Flowchart manual operation (`"flowChartManualOperation"`).
    FlowChartManualOperation = 97,
    /// Flowchart connector (`"flowChartConnector"`).
    FlowChartConnector = 98,
    /// Flowchart off-page connector (`"flowChartOffpageConnector"`).
    FlowChartOffpageConnector = 99,
    /// Flowchart delay (`"flowChartDelay"`).
    FlowChartDelay = 100,
    /// Flowchart merge (`"flowChartMerge"`).
    FlowChartMerge = 101,
    /// Flowchart extract (`"flowChartExtract"`).
    FlowChartExtract = 102,
    /// Flowchart magnetic disk (`"flowChartMagneticDisk"`).
    FlowChartMagneticDisk = 103,
    /// Flowchart display (`"flowChartDisplay"`).
    FlowChartDisplay = 104,
    /// Explosion 1 (`"irregularSeal1"`).
    IrregularSeal1 = 105,
    /// Explosion 2 (`"irregularSeal2"`).
    IrregularSeal2 = 106,
    /// 4-point star (`"star4"`).
    Star4 = 107,
    /// 6-point star (`"star6"`).
    Star6 = 108,
    /// 7-point star (`"star7"`).
    Star7 = 109,
    /// 8-point star (`"star8"`).
    Star8 = 110,
    /// 10-point star (`"star10"`).
    Star10 = 111,
    /// 12-point star (`"star12"`).
    Star12 = 112,
    /// 16-point star (`"star16"`).
    Star16 = 113,
    /// 24-point star (`"star24"`).
    Star24 = 114,
    /// 32-point star (`"star32"`).
    Star32 = 115,
    /// Ribbon down (`"ribbon"`).
    Ribbon = 116,
    /// Ribbon up (`"ribbon2"`).
    Ribbon2 = 117,
    /// Curved ribbon down (`"ellipseRibbon"`).
    EllipseRibbon = 118,
    /// Curved ribbon up (`"ellipseRibbon2"`).
    EllipseRibbon2 = 119,
    /// Vertical scroll (`"verticalScroll"`).
    VerticalScroll = 120,
    /// Horizontal scroll (`"horizontalScroll"`).
    HorizontalScroll = 121,
    /// Wave banner (`"wave"`).
    Wave = 122,
    /// Double wave banner (`"doubleWave"`).
    DoubleWave = 123,
    /// Oval callout (`"wedgeEllipseCallout"`).
    WedgeEllipseCallout = 124,
    /// Line callout 1 with border (`"borderCallout1"`).
    BorderCallout1 = 125,
    /// Line callout 2 with border (`"borderCallout2"`).
    BorderCallout2 = 126,
    /// Line callout 3 with border (`"borderCallout3"`).
    BorderCallout3 = 127,
    /// Line callout 1 with accent bar (`"accentCallout1"`).
    AccentCallout1 = 128,
    /// Line callout 2 with accent bar (`"accentCallout2"`).
    AccentCallout2 = 129,
    /// Line callout 3 with accent bar (`"accentCallout3"`).
    AccentCallout3 = 130,
    /// Line callout 1 without border (`"callout1"`).
    Callout1 = 131,
    /// Line callout 2 without border (`"callout2"`).
    Callout2 = 132,
    /// Line callout 3 without border (`"callout3"`).
    Callout3 = 133,
    /// Action button Back/Previous (`"actionButtonBackPrevious"`).
    ActionButtonBackPrevious = 134,
    /// Action button Forward/Next (`"actionButtonForwardNext"`).
    ActionButtonForwardNext = 135,
    /// Action button Beginning (`"actionButtonBeginning"`).
    ActionButtonBeginning = 136,
    /// Action button End (`"actionButtonEnd"`).
    ActionButtonEnd = 137,
    /// Action button Home (`"actionButtonHome"`).
    ActionButtonHome = 138,
    /// Action button Information (`"actionButtonInformation"`).
    ActionButtonInformation = 139,
    /// Action button Return (`"actionButtonReturn"`).
    ActionButtonReturn = 140,
    /// Action button Document (`"actionButtonDocument"`).
    ActionButtonDocument = 141,
    /// Action button Sound (`"actionButtonSound"`).
    ActionButtonSound = 142,
    /// Action button Movie (`"actionButtonMovie"`).
    ActionButtonMovie = 143,
    /// Action button Help (`"actionButtonHelp"`).
    ActionButtonHelp = 144,
    /// Action button Blank (`"actionButtonBlank"`).
    ActionButtonBlank = 145,
    /// Inverted diagonal line (`"lineInv"`).
    LineInv = 146,
    /// Non-isosceles trapezoid (`"nonIsoscelesTrapezoid"`).
    NonIsoscelesTrapezoid = 147,
    /// Pie wedge (`"pieWedge"`).
    PieWedge = 148,
    /// Left-right arrow callout (`"leftRightArrowCallout"`).
    LeftRightArrowCallout = 149,
    /// Up-down arrow callout (`"upDownArrowCallout"`).
    UpDownArrowCallout = 150,
    /// Quad arrow callout (`"quadArrowCallout"`).
    QuadArrowCallout = 151,
    /// Left circular arrow (`"leftCircularArrow"`).
    LeftCircularArrow = 152,
    /// Left-right circular arrow (`"leftRightCircularArrow"`).
    LeftRightCircularArrow = 153,
    /// Swoosh arrow (`"swooshArrow"`).
    SwooshArrow = 154,
    /// Double bracket pair (`"bracketPair"`).
    BracketPair = 155,
    /// Double brace pair (`"bracePair"`).
    BracePair = 156,
    /// Straight connector (`"straightConnector1"`).
    StraightConnector1 = 157,
    /// 2-segment bent elbow connector (`"bentConnector2"`).
    BentConnector2 = 158,
    /// 4-segment bent elbow connector (`"bentConnector4"`).
    BentConnector4 = 159,
    /// 5-segment bent elbow connector (`"bentConnector5"`).
    BentConnector5 = 160,
    /// 2-segment curved connector (`"curvedConnector2"`).
    CurvedConnector2 = 161,
    /// 4-segment curved connector (`"curvedConnector4"`).
    CurvedConnector4 = 162,
    /// 5-segment curved connector (`"curvedConnector5"`).
    CurvedConnector5 = 163,
    /// Line callout 1 with accent bar and border (`"accentBorderCallout1"`).
    AccentBorderCallout1 = 164,
    /// Line callout 2 with accent bar and border (`"accentBorderCallout2"`).
    AccentBorderCallout2 = 165,
    /// Line callout 3 with accent bar and border (`"accentBorderCallout3"`).
    AccentBorderCallout3 = 166,
    /// Left-right ribbon (`"leftRightRibbon"`).
    LeftRightRibbon = 167,
    /// Flowchart punched card (`"flowChartPunchedCard"`).
    FlowChartPunchedCard = 168,
    /// Flowchart punched tape (`"flowChartPunchedTape"`).
    FlowChartPunchedTape = 169,
    /// Flowchart summing junction (`"flowChartSummingJunction"`).
    FlowChartSummingJunction = 170,
    /// Flowchart OR (`"flowChartOr"`).
    FlowChartOr = 171,
    /// Flowchart collate (`"flowChartCollate"`).
    FlowChartCollate = 172,
    /// Flowchart sort (`"flowChartSort"`).
    FlowChartSort = 173,
    /// Flowchart offline storage (`"flowChartOfflineStorage"`).
    FlowChartOfflineStorage = 174,
    /// Flowchart online storage (`"flowChartOnlineStorage"`).
    FlowChartOnlineStorage = 175,
    /// Flowchart sequential-access magnetic tape (`"flowChartMagneticTape"`).
    FlowChartMagneticTape = 176,
    /// Flowchart direct-access magnetic drum (`"flowChartMagneticDrum"`).
    FlowChartMagneticDrum = 177,
    /// 6-tooth gear (`"gear6"`).
    Gear6 = 178,
    /// 9-tooth gear (`"gear9"`).
    Gear9 = 179,
    /// Funnel (`"funnel"`).
    Funnel = 180,
    /// Corner tabs (`"cornerTabs"`).
    CornerTabs = 181,
    /// Square tabs (`"squareTabs"`).
    SquareTabs = 182,
    /// Plaque tabs (`"plaqueTabs"`).
    PlaqueTabs = 183,
    /// Chart X (`"chartX"`).
    ChartX = 184,
    /// Chart star (`"chartStar"`).
    ChartStar = 185,
    /// Chart plus (`"chartPlus"`).
    ChartPlus = 186,
}

impl ShapePresetKind {
    /// All 187 supported DrawingML preset shape variants in deterministic order.
    pub const ALL: [Self; 187] = [
        Self::Rect,
        Self::RoundRect,
        Self::Ellipse,
        Self::Triangle,
        Self::RtTriangle,
        Self::Diamond,
        Self::Parallelogram,
        Self::Trapezoid,
        Self::Pentagon,
        Self::Hexagon,
        Self::Octagon,
        Self::Plus,
        Self::Heart,
        Self::Line,
        Self::RightArrow,
        Self::LeftArrow,
        Self::UpArrow,
        Self::DownArrow,
        Self::LeftRightArrow,
        Self::UpDownArrow,
        Self::Chevron,
        Self::Star5,
        Self::WedgeRectCallout,
        Self::CloudCallout,
        Self::Snip1Rect,
        Self::WedgeRoundRectCallout,
        Self::BentConnector3,
        Self::CurvedConnector3,
        Self::Snip2SameRect,
        Self::Snip2DiagRect,
        Self::SnipRoundRect,
        Self::Round1Rect,
        Self::Round2SameRect,
        Self::Round2DiagRect,
        Self::Heptagon,
        Self::Decagon,
        Self::Dodecagon,
        Self::Pie,
        Self::Chord,
        Self::Teardrop,
        Self::Frame,
        Self::HalfFrame,
        Self::Corner,
        Self::DiagStripe,
        Self::Plaque,
        Self::Can,
        Self::Cube,
        Self::Bevel,
        Self::Donut,
        Self::NoSmoking,
        Self::BlockArc,
        Self::FoldedCorner,
        Self::SmileyFace,
        Self::LightningBolt,
        Self::Sun,
        Self::Moon,
        Self::Cloud,
        Self::Arc,
        Self::LeftBracket,
        Self::RightBracket,
        Self::LeftBrace,
        Self::RightBrace,
        Self::QuadArrow,
        Self::LeftRightUpArrow,
        Self::BentArrow,
        Self::UturnArrow,
        Self::LeftUpArrow,
        Self::BentUpArrow,
        Self::CurvedRightArrow,
        Self::CurvedLeftArrow,
        Self::CurvedUpArrow,
        Self::CurvedDownArrow,
        Self::StripedRightArrow,
        Self::NotchedRightArrow,
        Self::HomePlate,
        Self::RightArrowCallout,
        Self::LeftArrowCallout,
        Self::UpArrowCallout,
        Self::DownArrowCallout,
        Self::CircularArrow,
        Self::MathPlus,
        Self::MathMinus,
        Self::MathMultiply,
        Self::MathDivide,
        Self::MathEqual,
        Self::MathNotEqual,
        Self::FlowChartProcess,
        Self::FlowChartAlternateProcess,
        Self::FlowChartDecision,
        Self::FlowChartInputOutput,
        Self::FlowChartPredefinedProcess,
        Self::FlowChartInternalStorage,
        Self::FlowChartDocument,
        Self::FlowChartMultidocument,
        Self::FlowChartTerminator,
        Self::FlowChartPreparation,
        Self::FlowChartManualInput,
        Self::FlowChartManualOperation,
        Self::FlowChartConnector,
        Self::FlowChartOffpageConnector,
        Self::FlowChartDelay,
        Self::FlowChartMerge,
        Self::FlowChartExtract,
        Self::FlowChartMagneticDisk,
        Self::FlowChartDisplay,
        Self::IrregularSeal1,
        Self::IrregularSeal2,
        Self::Star4,
        Self::Star6,
        Self::Star7,
        Self::Star8,
        Self::Star10,
        Self::Star12,
        Self::Star16,
        Self::Star24,
        Self::Star32,
        Self::Ribbon,
        Self::Ribbon2,
        Self::EllipseRibbon,
        Self::EllipseRibbon2,
        Self::VerticalScroll,
        Self::HorizontalScroll,
        Self::Wave,
        Self::DoubleWave,
        Self::WedgeEllipseCallout,
        Self::BorderCallout1,
        Self::BorderCallout2,
        Self::BorderCallout3,
        Self::AccentCallout1,
        Self::AccentCallout2,
        Self::AccentCallout3,
        Self::Callout1,
        Self::Callout2,
        Self::Callout3,
        Self::ActionButtonBackPrevious,
        Self::ActionButtonForwardNext,
        Self::ActionButtonBeginning,
        Self::ActionButtonEnd,
        Self::ActionButtonHome,
        Self::ActionButtonInformation,
        Self::ActionButtonReturn,
        Self::ActionButtonDocument,
        Self::ActionButtonSound,
        Self::ActionButtonMovie,
        Self::ActionButtonHelp,
        Self::ActionButtonBlank,
        Self::LineInv,
        Self::NonIsoscelesTrapezoid,
        Self::PieWedge,
        Self::LeftRightArrowCallout,
        Self::UpDownArrowCallout,
        Self::QuadArrowCallout,
        Self::LeftCircularArrow,
        Self::LeftRightCircularArrow,
        Self::SwooshArrow,
        Self::BracketPair,
        Self::BracePair,
        Self::StraightConnector1,
        Self::BentConnector2,
        Self::BentConnector4,
        Self::BentConnector5,
        Self::CurvedConnector2,
        Self::CurvedConnector4,
        Self::CurvedConnector5,
        Self::AccentBorderCallout1,
        Self::AccentBorderCallout2,
        Self::AccentBorderCallout3,
        Self::LeftRightRibbon,
        Self::FlowChartPunchedCard,
        Self::FlowChartPunchedTape,
        Self::FlowChartSummingJunction,
        Self::FlowChartOr,
        Self::FlowChartCollate,
        Self::FlowChartSort,
        Self::FlowChartOfflineStorage,
        Self::FlowChartOnlineStorage,
        Self::FlowChartMagneticTape,
        Self::FlowChartMagneticDrum,
        Self::Gear6,
        Self::Gear9,
        Self::Funnel,
        Self::CornerTabs,
        Self::SquareTabs,
        Self::PlaqueTabs,
        Self::ChartX,
        Self::ChartStar,
        Self::ChartPlus,
    ];
}

/// DrawingML preset stroke dash pattern (`ECMA-376 §20.1.10.48` `ST_PresetLineDashVal`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ShapeStrokeDash {
    /// Solid continuous stroke (`"solid"`, default).
    #[default]
    Solid = 0,
    /// Dashed stroke (`"dash"`).
    Dash = 1,
    /// Dotted stroke (`"dot"`).
    Dot = 2,
    /// Alternating dash-dot stroke (`"dashDot"`).
    DashDot = 3,
}

impl ShapeStrokeDash {
    /// Returns the exact DrawingML `a:prstDash/@val` token.
    #[must_use]
    pub const fn as_prst_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Dash => "dash",
            Self::Dot => "dot",
            Self::DashDot => "dashDot",
        }
    }

    /// Parses a DrawingML `a:prstDash/@val` token into a [`ShapeStrokeDash`].
    #[must_use]
    pub fn from_prst_str(val: &str) -> Option<Self> {
        match val {
            "solid" => Some(Self::Solid),
            "dash" | "sysDash" | "lgDash" => Some(Self::Dash),
            "dot" | "sysDot" => Some(Self::Dot),
            "dashDot" | "lgDashDot" | "sysDashDot" | "lgDashDotDot" | "sysDashDotDot" => {
                Some(Self::DashDot)
            }
            _ => None,
        }
    }
}
