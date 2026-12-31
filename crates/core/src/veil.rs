//! Hides what a large service is made of from the compiler, which would otherwise spend its time there.
//!
//! An `async fn` of a trait returns a boxed future that can cross threads (`Send`). For each of them, the compiler proves it
//! again from scratch, going through everything the future holds, down to the last field of the last service. The services of
//! the server hold one another, so each proof went through nearly all of them, which took nearly half of the compile time of
//! neo-server.
//!
//! A [`Veil`] stops the proof at once: it is made a single time, where the service is built. Nothing else changes. The fields
//! are used as before, and a service that cannot cross threads is still refused, without any `unsafe`.
//!
//! Worth it for the few services that nearly everything holds ([`veiled!`](crate::veiled)), and for no other: measured, the
//! next ones bring nothing.

use std::ops::{Deref, DerefMut};

/// What a veil hides: only `dyn Held<T>` is seen from outside, and it says `Send + Sync` by itself.
trait Held<T>: Send + Sync {
    fn get(&self) -> &T;
    fn get_mut(&mut self) -> &mut T;
}

impl<T: Send + Sync> Held<T> for T {
    fn get(&self) -> &T {
        self
    }
    fn get_mut(&mut self) -> &mut T {
        self
    }
}

/// A `Box<T>` that does not show `T` to the proofs of `Send` and `Sync`. What cannot cross threads does not enter:
///
/// ```compile_fail,E0277
/// neo_core::veil::Veil::new(std::rc::Rc::new(1));
/// ```
pub struct Veil<T: 'static>(Box<dyn Held<T>>);

impl<T: Send + Sync> Veil<T> {
    pub fn new(value: T) -> Veil<T> {
        Veil(Box::new(value))
    }
}

impl<T> Deref for Veil<T> {
    type Target = T;
    fn deref(&self) -> &T {
        (*self.0).get()
    }
}

impl<T> DerefMut for Veil<T> {
    fn deref_mut(&mut self) -> &mut T {
        (*self.0).get_mut()
    }
}

/// Declares `$name`, a service whose fields are those of `$fields`, behind a [`Veil`]. Built with `$name::veil($fields { … })`.
#[macro_export]
macro_rules! veiled {
    ($(#[$doc:meta])* $vis:vis struct $name:ident($fields:ident);) => {
        $(#[$doc])*
        $vis struct $name($crate::veil::Veil<$fields>);

        impl $name {
            fn veil(fields: $fields) -> $name {
                $name($crate::veil::Veil::new(fields))
            }
        }

        impl ::std::ops::Deref for $name {
            type Target = $fields;
            fn deref(&self) -> &$fields {
                &self.0
            }
        }

        impl ::std::ops::DerefMut for $name {
            fn deref_mut(&mut self) -> &mut $fields {
                &mut self.0
            }
        }
    };
}

#[cfg(test)]
mod tests {
    pub struct Parts {
        name: String,
        turns: u32,
    }

    veiled! {
        /// A service.
        struct Service(Parts);
    }

    impl Service {
        fn with_name(mut self, name: &str) -> Service {
            self.name = name.into();
            self
        }
        fn turn(&mut self) -> u32 {
            self.turns += 1;
            self.turns
        }
    }

    #[test]
    fn the_fields_are_used_as_before() {
        let mut s = Service::veil(Parts {
            name: String::new(),
            turns: 0,
        })
        .with_name("layer");
        assert_eq!((s.turn(), s.turn()), (1, 2));
        assert_eq!((s.name.as_str(), s.turns), ("layer", 2));
    }
}
