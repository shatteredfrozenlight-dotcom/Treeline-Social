#![doc = include_str!("../readme.md")]
#![no_std]

/// Defines an external function to import.
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        extern $abi {
            pub fn $($function)*;
        }
    )
}
