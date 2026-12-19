// Copyright (C) 2026 Mercury Li
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License version 3 as
// published by the Free Software Foundation.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

//! What is done with a connection of a filtered app, whoever brought it:
//! the host it asks for is read, and the connection is refused, handed on
//! untouched or decrypted and its requests filtered (`mitm`). Bringing the
//! connections here, connecting on as the app and having the app trust the
//! authority are for the program that uses this: `mitm::Ctx` is where it
//! says how.

pub mod allow;
pub mod app_policy;
pub mod apps;
pub mod backup;
pub mod ca;
pub mod catalog;
pub mod cli;
pub mod clienthello;
pub mod clock;
pub mod cosmetic;
mod diagnostics;
pub mod dns;
pub mod dns_config;
pub mod dns_upstream;
mod encoding;
pub mod exclusions;
pub mod files;
pub mod filter;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod host;
mod html;
mod htmlfilter;
mod jsonpath;
pub mod limits;
mod list_files;
mod list_regex;
mod list_url;
pub mod live;
pub mod malformed;
mod media_type;
pub mod mitm;
pub mod paths;
pub mod pause;
pub mod pins;
mod playlist;
pub mod policy;
pub mod protocol;
mod protocol_types;
pub mod proxy_config;
mod public_suffix;
pub mod quic;
pub mod relay;
mod rewrite;
mod rule;
pub mod rulecheck;
pub mod runtime;
pub mod settings;
pub mod sources;
pub mod sources_local;
pub mod sources_replace;
pub mod state;
pub mod stats;
pub mod stealth;
pub mod temporary;
pub mod tls;
pub mod update;
pub mod userscript;

#[cfg(test)]
mod test_support;
