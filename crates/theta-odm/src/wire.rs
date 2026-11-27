//! The modules' USB serial protocol: not ported yet.
//!
//! From the plug-in's metadata (Theta.Odm.Core): each packet carries a start
//! marker, the module address (with a broadcast address), a transmission count,
//! a command count, a 16-bit main command (Query, Set, Control, Broadcast), an
//! 8-bit sub-command and data, ending in a 16-bit checksum. Sub-commands are
//! the `Query` (27), `Setting` (12) and `Control` (18) lists below, in the
//! plug-in's order; their numeric codes, the byte layout and the checksum
//! aren't in the metadata.
//!
//! To finish this module, port `Packet.Build`, `Packet.Checksum16`,
//! `PacketDecoder.Push` and the enum values from the plug-in's source.

pub const QUERIES: [&str; 27] = [
    "SerialNumber",
    "LedEnabled",
    "ErrorCode",
    "AccelTimeMs",
    "AccelTimeMaxMs",
    "AccelTimeMinMs",
    "ActualRpm",
    "TargetRpm",
    "Direction",
    "MaxRpm",
    "MinRpm",
    "RpmUpperLimit",
    "RpmLowerLimit",
    "TimerRemainingS",
    "MixStatus",
    "ClampSelfTest",
    "ClampStatus",
    "Temperatures",
    "TargetTempC",
    "ProductTempMaxC",
    "ProductTempMinC",
    "UserTempMaxC",
    "UserTempMinC",
    "HoldRemainingS",
    "HoldTimeS",
    "TempStatus",
    "SimpleModeTempC",
];

pub const SETTINGS: [&str; 12] = [
    "AccelTimeMs",
    "TargetRpm",
    "Direction",
    "Program",
    "RpmUpperLimit",
    "RpmLowerLimit",
    "ClampSelfTest",
    "TargetTempC",
    "HoldTimeS",
    "UserTempMaxC",
    "UserTempMinC",
    "SimpleModeTempC",
];

pub const CONTROLS: [&str; 18] = [
    "EmergencyStop",
    "SetLed",
    "SetTempLed",
    "ClearErrors",
    "Reboot",
    "HomeLock",
    "HomeUnlocked",
    "StartMix",
    "StartMixTimed",
    "StartProgram",
    "StopMix",
    "Clamp",
    "Unclamp",
    "TempOn",
    "TempOff",
    "TempReset",
    "SimpleModeOn",
    "SimpleModeOff",
];

/// What a real (non-demo) module says until the protocol is ported.
pub const NOT_PORTED: &str =
    "theta ODM USB protocol (packet layout, codes and checksum still to port from the plug-in source)";
