//! Icons — inline SVG in the lucide style (ISC), `stroke: currentColor` to
//! inherit the text color. Set added in one go (some icons are waiting for
//! their consumers — upcoming pages).

#![allow(dead_code)]

use dioxus::prelude::*;

macro_rules! icon {
    ($name:ident, $($d:expr),+ $(,)?) => {
        #[component]
        pub fn $name(class: Option<String>) -> Element {
            rsx! {
                svg {
                    class: class.unwrap_or_default(),
                    xmlns: "http://www.w3.org/2000/svg",
                    view_box: "0 0 24 24",
                    fill: "none",
                    stroke: "currentColor",
                    "stroke-width": "2",
                    "stroke-linecap": "round",
                    "stroke-linejoin": "round",
                    $( path { d: $d } )+
                }
            }
        }

    };
    // An icon a type may take: its drawing also as a constant, for a canvas (the case
    // graph, cases.md D1511).
    ($name:ident as $paths:ident, $($d:expr),+ $(,)?) => {
        icon!($name, $($d),+);
        pub const $paths: &[&str] = &[$($d),+];
    };
}

// Branding / navigation
icon!(
    Zap,
    "M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"
);
icon!(
    Home,
    "m3 9 9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    "M9 22V12h6v10"
);
icon!(
    Map,
    "M14.106 5.553a2 2 0 0 0 1.788 0l3.659-1.83A1 1 0 0 1 21 4.619v12.764a1 1 0 0 1-.553.894l-4.553 2.277a2 2 0 0 1-1.788 0l-4.212-2.106a2 2 0 0 0-1.788 0l-3.659 1.83A1 1 0 0 1 3 19.381V6.618a1 1 0 0 1 .553-.894l4.553-2.277a2 2 0 0 1 1.788 0z",
    "M15 5.764v15",
    "M9 3.236v15"
);
icon!(
    MapPin as MAP_PIN_PATHS,
    "M20 10c0 4.993-5.539 10.193-7.399 11.799a1 1 0 0 1-1.202 0C9.539 20.193 4 14.993 4 10a8 8 0 0 1 16 0",
    "M12 13a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"
);
icon!(
    Cpu as CPU_PATHS,
    "M4 4h16a0 0 0 0 1 0 0v16a0 0 0 0 1 0 0H4a0 0 0 0 1 0 0V4a0 0 0 0 1 0 0z",
    "M9 9h6v6H9z",
    "M15 2v2",
    "M15 20v2",
    "M2 15h2",
    "M2 9h2",
    "M20 15h2",
    "M20 9h2",
    "M9 2v2",
    "M9 20v2"
);
icon!(Gauge, "m12 14 4-4", "M3.34 19a10 10 0 1 1 17.32 0");
icon!(
    Package as PACKAGE_PATHS,
    "M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z",
    "m3.3 7 8.7 5 8.7-5",
    "M12 22V12"
);
// Edge collectors ("Edges" nav): router (group) and globe (browser
// collector).
icon!(
    Router,
    "M4 14h16a2 2 0 0 1 2 2v2a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-2a2 2 0 0 1 2-2z",
    "M6.01 18H6",
    "M10.01 18H10",
    "M14 18h.01",
    "M12 14v-4",
    "m8.5 8.5a5 5 0 0 1 7 0",
    "M5.6 5.6a9 9 0 0 1 12.8 0"
);
icon!(
    Globe as GLOBE_PATHS,
    "M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0",
    "M2 12h20",
    "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"
);
// "Data" group (nav) — lucide database (cylinder).
icon!(
    Database as DATABASE_PATHS,
    "M3 5a9 3 0 0 0 18 0a9 3 0 0 0 -18 0",
    "M3 5v14a9 3 0 0 0 18 0V5",
    "M3 12a9 3 0 0 0 18 0"
);
icon!(
    Wrench as WRENCH_PATHS,
    "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"
);
icon!(
    Building as BUILDING_PATHS,
    "M4 22h16a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2H8a2 2 0 0 0-2 2v16a2 2 0 0 1-2 2Zm0 0a2 2 0 0 1-2-2v-9c0-1.1.9-2 2-2h2",
    "M18 14h-8",
    "M15 18h-5",
    "M10 6h8v4h-8V6Z"
);
icon!(
    User as USER_PATHS,
    "M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2",
    "M12 3a4 4 0 1 0 0 8 4 4 0 0 0 0-8"
);

// Media (D21)
icon!(
    Image as IMAGE_PATHS,
    "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    "M9 7a2 2 0 1 0 0 4 2 2 0 1 0 0-4",
    "m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"
);
icon!(
    Camera as CAMERA_PATHS,
    "M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z",
    "M15 9a3 3 0 1 0 0 6 3 3 0 1 0 0-6"
);
icon!(
    Video,
    "m16 13 5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5",
    "M4 6h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2z"
);
icon!(
    Cube as CUBE_PATHS,
    "M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z",
    "m3.3 7 8.7 5 8.7-5",
    "M12 22V12"
);
icon!(
    Upload,
    "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4",
    "m17 8-5-5-5 5",
    "M12 3v12"
);

// Interface
icon!(Menu, "M4 6h16", "M4 12h16", "M4 18h16");
icon!(
    Smartphone,
    "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z",
    "M12 18h.01"
);
icon!(
    Monitor,
    "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M8 21h8",
    "M12 17v4"
);
// Self-hosted server ("self-hosted" section of the login page)
icon!(
    Server as SERVER_PATHS,
    "M4 2h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z",
    "M6 6h.01",
    "M4 14h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2z",
    "M6 18h.01"
);
icon!(X, "M18 6 6 18", "M6 6l12 12");
icon!(Ellipsis, "M5 12h.01", "M12 12h.01", "M19 12h.01");
icon!(ChevronDown, "m6 9 6 6 6-6");
icon!(ChevronRight, "m9 18 6-6-6-6");
icon!(ChevronLeft, "m15 18-6-6 6-6");
icon!(ChevronUp, "m18 15-6-6-6 6");
icon!(
    ExternalLink,
    "M15 3h6v6",
    "M10 14 21 3",
    "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"
);
icon!(
    SquareDashed,
    "M5 3a2 2 0 0 0-2 2",
    "M19 3a2 2 0 0 1 2 2",
    "M21 19a2 2 0 0 1-2 2",
    "M5 21a2 2 0 0 1-2-2",
    "M9 3h1",
    "M9 21h1",
    "M14 3h1",
    "M14 21h1",
    "M3 9v1",
    "M21 9v1",
    "M3 14v1",
    "M21 14v1"
);
icon!(
    Columns3,
    "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
    "M9 3v18",
    "M15 3v18"
);
// Playback
icon!(Play as PLAY_PATHS, "M6 3l14 9-14 9z");
icon!(Pause, "M6 4h4v16H6z", "M14 4h4v16h-4z");
icon!(
    ToggleRight,
    "M8 5h8a7 7 0 0 1 0 14H8A7 7 0 0 1 8 5z",
    "M16 9a3 3 0 1 0 0 6 3 3 0 1 0 0-6z"
);
icon!(
    SlidersHorizontal,
    "M21 4h-7",
    "M10 4H3",
    "M21 12h-9",
    "M8 12H3",
    "M21 20h-5",
    "M12 20H3",
    "M14 2v4",
    "M8 10v4",
    "M16 18v4"
);
icon!(
    Pointer,
    "M12 3a9 9 0 1 0 0 18 9 9 0 1 0 0-18z",
    "M12 8a4 4 0 1 0 0 8 4 4 0 1 0 0-8z"
);
icon!(WidthFull, "m18 8 4 4-4 4", "m6 8-4 4 4 4", "M2 12h20");
icon!(
    WidthHalf,
    "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
    "M12 3v18"
);
// Folders of the D42 tree (/tree).
icon!(
    Folder as FOLDER_PATHS,
    "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"
);
icon!(Plus, "M5 12h14", "M12 5v14");
icon!(
    Dumbbell,
    "M17.596 12.768a2 2 0 1 0 2.829-2.829l-1.768-1.767a2 2 0 0 0 2.828-2.829l-2.828-2.828a2 2 0 0 0-2.829 2.828l-1.767-1.768a2 2 0 1 0-2.829 2.829z",
    "m2.5 21.5 1.4-1.4",
    "m20.1 3.9 1.4-1.4",
    "M5.343 21.485a2 2 0 1 0 2.829-2.828l1.767 1.768a2 2 0 1 0 2.829-2.829l-6.364-6.364a2 2 0 1 0-2.829 2.829l1.768 1.767a2 2 0 0 0-2.828 2.829z",
    "m9.6 14.4 4.8-4.8"
);
// Pinout zoom (catalog modal, pinout editor).
icon!(
    ZoomIn,
    "M11 3a8 8 0 1 0 0 16 8 8 0 0 0 0-16z",
    "m21 21-4.3-4.3",
    "M11 8v6",
    "M8 11h6"
);
icon!(
    ZoomOut,
    "M11 3a8 8 0 1 0 0 16 8 8 0 0 0 0-16z",
    "m21 21-4.3-4.3",
    "M8 11h6"
);
// Inline rename (editor shell) — lucide pencil.
icon!(
    Pencil,
    "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z",
    "m15 5 4 4"
);
icon!(
    Search,
    "M11 3a8 8 0 1 0 0 16 8 8 0 0 0 0-16",
    "m21 21-4.3-4.3"
);
icon!(
    Trash2,
    "M3 6h18",
    "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6",
    "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
    "M10 11v6",
    "M14 11v6"
);
icon!(Check, "M20 6 9 17l-5-5");
// Drawn for PneX: a five-point star (the main image of an object, D1511).
icon!(
    Star,
    "M12 3.1 14.47 9.2 21.04 9.66 15.99 13.9 17.58 20.29 12 16.8 6.42 20.29 8.01 13.9 2.96 9.66 9.53 9.2z"
);
icon!(
    LogOut,
    "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4",
    "m16 17 5-5-5-5",
    "M21 12H9"
);
icon!(
    RefreshCw,
    "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8",
    "M21 3v5h-5",
    "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16",
    "M8 16H3v5"
);
icon!(
    Download,
    "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4",
    "m7 10 5 5 5-5",
    "M12 15V3"
);
icon!(
    BookOpen as BOOK_OPEN_PATHS,
    "M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z",
    "M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"
);
icon!(
    ShoppingCart,
    "M6 6h15l-1.58 7.42a2 2 0 0 1-1.96 1.58H8.4a2 2 0 0 1-1.96-1.58L4.5 3H2",
    "M9 20a1 1 0 1 0 0 2 1 1 0 0 0 0-2",
    "M18 20a1 1 0 1 0 0 2 1 1 0 0 0 0-2"
);

// Statuses
icon!(
    CheckCircle,
    "M22 11.08V12a10 10 0 1 1-5.93-9.14",
    "m9 11 3 3L22 4"
);
icon!(
    AlertTriangle,
    "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3Z",
    "M12 9v4",
    "M12 17h.01"
);
icon!(
    Info,
    "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20",
    "M12 16v-4",
    "M12 8h.01"
);
icon!(
    Key,
    "m21 2-2 2m-7.61 7.61a5.5 5.5 0 1 1-7.778 7.778 5.5 5.5 0 0 1 7.777-7.777zm0 0L15.5 7.5m0 0 3 3L22 7l-3-3m-3.5 3.5L19 4"
);
icon!(
    Wifi,
    "M5 13a10 10 0 0 1 14 0",
    "M8.5 16.5a5 5 0 0 1 7 0",
    "M2 8.82a15 15 0 0 1 20 0",
    "M12 20h.01"
);
icon!(LineChart, "M3 3v18h18", "m19 9-5 5-4-4-3 3");
icon!(
    Workflow as WORKFLOW_PATHS,
    "M15 13H19A2 2 0 0 1 21 15V19A2 2 0 0 1 19 21H15A2 2 0 0 1 13 19V15A2 2 0 0 1 15 13Z",
    "M7 11v4a2 2 0 0 0 2 2h4",
    "M5 3H9A2 2 0 0 1 11 5V9A2 2 0 0 1 9 11H5A2 2 0 0 1 3 9V5A2 2 0 0 1 5 3Z"
);
// Flows ("Flow" nav) — "Flows" entry of the group (Workflow = group button).
icon!(Activity as ACTIVITY_PATHS, "M22 12h-4l-3 9L9 3l-3 9H2");
// Notifications (D49–D54) — lucide bell.
icon!(
    Bell,
    "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9",
    "M10.3 21a1.94 1.94 0 0 0 3.4 0"
);
// Notification channels (kind icons, Notifications page).
icon!(
    BellRing,
    "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9",
    "M10.3 21a1.94 1.94 0 0 0 3.4 0",
    "M4 2C3 3 2 5 2 7",
    "M22 7c0-2-1-4-2-3"
);
icon!(Send, "m22 2-7 20-4-9-9-4Z", "M22 2 11 13");
icon!(Hash, "M4 9h16", "M4 15h16", "M10 3L8 21", "M16 3l-2 18");
icon!(
    MessageCircle,
    "M21 11.5a8.38 8.38 0 0 1-.9 3.8a8.5 8.5 0 0 1-8.5 8.5a8.38 8.38 0 0 1-3.8-.9L3 21l1.79-4.28a8.38 8.38 0 0 1-.9-3.8a8.5 8.5 0 0 1 8.5-8.5a8.38 8.38 0 0 1 3.8.9"
);
icon!(
    Mail,
    "M4 4h16c1.1 0 2 .9 2 2v12c0 1.1-.9 2-2 2H4c-1.1 0-2-.9-2-2V6c0-1.1.9-2 2-2z",
    "m22 6-10 7L2 6"
);
// Fluid mixtures (lucide layers — stacking of the components).
icon!(
    Layers as LAYERS_PATHS,
    "M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z",
    "m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65",
    "m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"
);

icon!(
    Itinerary,
    "M9 19a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
    "M9 19h8.5a3.5 3.5 0 0 0 0-7h-11a3.5 3.5 0 0 1 0-7H15",
    "M21 5a3 3 0 1 1-6 0 3 3 0 1 1 6 0"
);

// SCADA Studio (editor tools)
icon!(ArrowLeft, "m12 19-7-7 7-7", "M19 12H5");
icon!(
    MousePointer,
    "m3 3 7.07 16.97 2.51-7.39 7.39-2.51L3 3z",
    "m13 13 6 6"
);
icon!(Spline, "M3 17c4-8 14 8 18-6");
icon!(
    Shapes,
    "M8.3 10a.7.7 0 0 1-.626-1.079L11.4 3a.7.7 0 0 1 1.198-.043L16.3 8.9a.7.7 0 0 1-.572 1.1Z",
    "M4 14h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1z",
    "M21 17.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0z"
);
icon!(
    Undo,
    "M3 7v6h6",
    "M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"
);
icon!(
    Redo,
    "M21 7v6h-6",
    "M3 17a9 9 0 0 1 9-9 9 9 0 0 1 6 2.3L21 13"
);
icon!(
    Save,
    "M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z",
    "M17 21v-8H7v8",
    "M7 3v5h8"
);
icon!(
    History,
    "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8",
    "M3 3v5h5",
    "M12 7v5l4 2"
);
icon!(
    Trash,
    "M3 6h18",
    "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6",
    "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"
);

// Editor shell (sidebar rail + type palette) — lucide paths.
icon!(
    PanelLeftClose,
    "M3 3h18a0 0 0 0 1 0 0v18a0 0 0 0 1 0 0H3a0 0 0 0 1 0 0V3a0 0 0 0 1 0 0z",
    "M9 3v18",
    "m16 15-3-3 3-3"
);
icon!(
    PanelLeftOpen,
    "M3 3h18a0 0 0 0 1 0 0v18a0 0 0 0 1 0 0H3a0 0 0 0 1 0 0V3a0 0 0 0 1 0 0z",
    "M9 3v18",
    "m14 9 3 3-3 3"
);
icon!(
    Calculator,
    "M6 2h12a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z",
    "M8 6h8",
    "M16 14v4",
    "M16 10h.01",
    "M12 10h.01",
    "M8 10h.01",
    "M12 14h.01",
    "M8 14h.01",
    "M12 18h.01",
    "M8 18h.01"
);
icon!(
    Thermometer as THERMOMETER_PATHS,
    "M14 4v10.54a4 4 0 1 1-4 0V4a2 2 0 0 1 4 0Z"
);
icon!(
    Snowflake,
    "M2 12h20",
    "M12 2v20",
    "m20 16-4-4 4-4",
    "m4 8 4 4-4 4",
    "m16 4-4 4-4-4",
    "m8 20 4-4 4 4"
);
icon!(
    Eye,
    "M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7",
    "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"
);
icon!(
    Braces,
    "M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1",
    "M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"
);
icon!(
    Bug,
    "m8 2 1.88 1.88",
    "M14.12 3.88 16 2",
    "M9 7.13v-1a3.003 3.003 0 1 1 6 0v1",
    "M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6",
    "M12 20v-9",
    "M6.53 9C4.6 8.8 3 7.1 3 5",
    "M6 13H2",
    "M3 21c0-2.1 1.7-3.9 3.8-4",
    "M20.97 5c0 2.1-1.6 3.8-3.5 4",
    "M22 13h-4",
    "M17.2 17c2.1.1 3.8 1.9 3.8 4"
);
icon!(
    Puzzle,
    "M19.439 7.85c-.049.322.059.648.289.878l1.568 1.568c.47.47.706 1.087.706 1.704s-.235 1.233-.706 1.704l-1.611 1.611a.98.98 0 0 1-.837.276c-.47-.07-.802-.48-.968-.925a2.501 2.501 0 1 0-3.214 3.214c.446.166.855.497.925.968a.979.979 0 0 1-.276.837l-1.61 1.61a2.404 2.404 0 0 1-1.705.707 2.402 2.402 0 0 1-1.704-.706l-1.568-1.568a1.026 1.026 0 0 0-.877-.29c-.493.074-.84.504-1.02.968a2.5 2.5 0 1 1-3.237-3.237c.464-.18.894-.527.967-1.02a1.026 1.026 0 0 0-.289-.877l-1.568-1.568A2.402 2.402 0 0 1 1.998 12c0-.617.236-1.234.706-1.704L4.23 8.77c.24-.24.581-.353.917-.303.515.077.877.528 1.073 1.01a2.5 2.5 0 1 0 3.259-3.259c-.482-.196-.933-.558-1.01-1.073-.05-.336.062-.676.303-.917l1.525-1.525A2.402 2.402 0 0 1 12 1.998c.617 0 1.234.236 1.704.706l1.568 1.568c.23.23.556.338.877.29.493-.074.84-.504 1.02-.968a2.5 2.5 0 1 1 3.237 3.237c-.464.18-.894.527-.967 1.02Z"
);

// Card detail (D139): four square corners, original drawing.
icon!(
    Maximize,
    "M4 9V4h5",
    "M20 9V4h-5",
    "M4 15v5h5",
    "M20 15v5h-5"
);
// Hand mode of a zoomed picture: four arrows, original drawing.
icon!(
    Pan,
    "M12 3v18",
    "M3 12h18",
    "m9 6 3-3 3 3",
    "m9 18 3 3 3-3",
    "m6 9-3 3 3 3",
    "m18 9 3 3-3 3"
);
// D42 labels (lucide "tag").
icon!(
    Tag as TAG_PATHS,
    "M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z",
    "M7.5 7.5h.01"
);
// Ontology type icons used by the shipped packs and system types (lucide).
icon!(
    Flag as FLAG_PATHS,
    "M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z",
    "M4 22v-7"
);
icon!(
    Landmark as LANDMARK_PATHS,
    "M3 22h18",
    "M6 18v-7",
    "M10 18v-7",
    "M14 18v-7",
    "M18 18v-7",
    "M12 2l8 5H4z"
);
// Pack type icons (cases.md D1133): every name a shipped pack declares.
icon!(
    ChartLine as CHART_LINE_PATHS,
    "M3 3v16a2 2 0 0 0 2 2h16",
    "m19 9-5 5-4-4-3 3"
);
icon!(
    ShieldAlert as SHIELD_ALERT_PATHS,
    "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z",
    "M12 8v4",
    "M12 16h.01"
);
icon!(
    List as LIST_PATHS,
    "M3 6h.01",
    "M3 12h.01",
    "M3 18h.01",
    "M8 6h13",
    "M8 12h13",
    "M8 18h13"
);
icon!(
    Link,
    "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71",
    "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"
);
icon!(
    File as FILE_PATHS,
    "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z",
    "M14 2v4a2 2 0 0 0 2 2h4"
);
icon!(
    Calendar as CALENDAR_PATHS,
    "M8 2v4",
    "M16 2v4",
    "M3 10h18",
    "M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"
);
icon!(
    Newspaper as NEWSPAPER_PATHS,
    "M4 22h16a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2H8a2 2 0 0 0-2 2v16a2 2 0 0 1-2 2Zm0 0a2 2 0 0 1-2-2v-9c0-1.1.9-2 2-2h2",
    "M18 14h-8",
    "M15 18h-5",
    "M10 6h8v4h-8V6Z"
);
icon!(
    FileText as FILE_TEXT_PATHS,
    "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z",
    "M14 2v4a2 2 0 0 0 2 2h4",
    "M10 9H8",
    "M16 13H8",
    "M16 17H8"
);
icon!(
    Radio as RADIO_PATHS,
    "M4.9 19.1C1 15.2 1 8.8 4.9 4.9",
    "M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5",
    "M10 12a2 2 0 1 0 4 0a2 2 0 1 0-4 0",
    "M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5",
    "M19.1 4.9C23 8.8 23 15.1 19.1 19"
);

// Navigation: assistant entry and settings group.
icon!(
    Sparkles as SPARKLES_PATHS,
    "M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z",
    "M20 3v4",
    "M22 5h-4",
    "M4 17v2",
    "M5 18H3"
);
icon!(
    Settings,
    "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z",
    "M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0"
);
