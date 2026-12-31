//! Reads which wallpapers somebody has marked as favorites on Steam.
//!
//! Steam keeps Workshop favorites on its servers only, but shows those of a public profile to
//! everybody, so neither a login nor a key is needed. What its page has in it:
//!
//! - a link with `data-publishedfileid="<Workshop ID>"` for each favorite, at most 30 of them;
//! - `Showing 1-30 of 94 entries` in the element `workshopBrowsePagingInfo`;
//! - the element `no_items` instead when there are none, also after the last page;
//! - the element `profile_private_info` instead when the profile is private.

use std::collections::BTreeSet;

use crate::we_import::{Known, workshop_id};
use crate::workshop::{STEAM_HOST, WE_APP_ID, winhttp_https_get};

/// Why the favorites could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FavoritesError {
    /// Steam has no such profile.
    NoProfile,
    /// The profile is private.
    Private,
    /// Steam could not be reached, or its page is not the one described above.
    Failed(String),
}

/// The Steam profile that `text` is a link to, as `https://steamcommunity.com/id/<name>` or
/// `https://steamcommunity.com/profiles/<number>`. The link may lead to a page of the profile, and
/// the number alone will do.
#[must_use]
pub fn profile_link(text: &str) -> Option<String> {
    let text = text.trim();
    let is_number = |part: &str| part.len() == 17 && part.bytes().all(|b| b.is_ascii_digit());
    if is_number(text) {
        return Some(format!("https://{STEAM_HOST}/profiles/{text}"));
    }
    let rest = after(text, "https://")
        .or_else(|| after(text, "http://"))
        .unwrap_or(text);
    let rest = after(rest, "www.").unwrap_or(rest);
    let mut parts = after(rest, STEAM_HOST)?
        .strip_prefix('/')?
        .split(['/', '?', '#']);
    let (kind, name) = (parts.next()?, parts.next()?);
    let is_name = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if kind.eq_ignore_ascii_case("id") && is_name {
        Some(format!("https://{STEAM_HOST}/id/{name}"))
    } else if kind.eq_ignore_ascii_case("profiles") && is_number(name) {
        Some(format!("https://{STEAM_HOST}/profiles/{name}"))
    } else {
        None
    }
}

/// What follows `prefix` in `text`, whatever the case of its letters.
fn after<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))?;
    text.get(prefix.len()..)
}

/// The Workshop IDs of the Wallpaper Engine favorites of a profile, given its [`profile_link`].
pub fn fetch_favorites(link: &str) -> Result<BTreeSet<String>, FavoritesError> {
    let profile = after(link, "https://")
        .and_then(|rest| after(rest, STEAM_HOST))
        .ok_or(FavoritesError::NoProfile)?;
    read_all(|page| {
        // Steam shows 9 to a page when asked for more than 30.
        let path = format!(
            "{profile}/myworkshopfiles/?appid={WE_APP_ID}&browsefilter=myfavorites&numperpage=30&p={page}&l=english"
        );
        winhttp_https_get(STEAM_HOST, &path)
    })
}

/// Reads page after page with `get`.
fn read_all(
    get: impl Fn(u32) -> Result<String, String>,
) -> Result<BTreeSet<String>, FavoritesError> {
    let mut ids = BTreeSet::new();
    for number in 1.. {
        let page = read_page(&get(number).map_err(FavoritesError::Failed)?)?;
        let before = ids.len();
        ids.extend(page.ids);
        // A page that brings nothing new ends it too, so that it always ends.
        if page.last || ids.len() == before {
            break;
        }
    }
    Ok(ids)
}

/// One page of the list.
#[derive(Debug, PartialEq, Eq)]
struct Page {
    ids: Vec<String>,
    last: bool,
}

fn read_page(html: &str) -> Result<Page, FavoritesError> {
    let ids: Vec<String> = html
        .split("data-publishedfileid=\"")
        .skip(1)
        .filter_map(|rest| Some(rest.split_once('"')?.0))
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_string)
        .collect();
    if !ids.is_empty() {
        return Ok(Page {
            ids,
            last: is_last(html),
        });
    }
    if html.contains("id=\"no_items\"") {
        Ok(Page { ids, last: true })
    } else if html.contains("profile_private_info") {
        Err(FavoritesError::Private)
    } else if html.contains("The specified profile could not be found") {
        Err(FavoritesError::NoProfile)
    } else {
        Err(FavoritesError::Failed(
            "the answer was not a list of favorites".to_string(),
        ))
    }
}

/// Whether `Showing 91-94 of 94 entries` says that nothing follows.
fn is_last(html: &str) -> bool {
    let Some(info) = html
        .split_once("workshopBrowsePagingInfo\">")
        .and_then(|(_, rest)| rest.split('<').next())
    else {
        return false;
    };
    let numbers: Vec<u32> = info
        .replace(',', "")
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|number| number.parse().ok())
        .collect();
    matches!(numbers[..], [_, to, of] if to >= of)
}

/// The keys of the wallpapers of `library` that are among `ids`, and how many of `ids` it lacks.
#[must_use]
pub fn find_installed<'a>(ids: &BTreeSet<String>, library: &[Known<'a>]) -> (Vec<&'a str>, usize) {
    let mut found = BTreeSet::new();
    let mut keys = Vec::new();
    for wallpaper in library {
        // The folder Steam made has the right ID. The one in `project.json` can be that of another
        // wallpaper, which this one was made from.
        let id = workshop_id(wallpaper.key).unwrap_or(wallpaper.id);
        if ids.contains(id) {
            found.insert(id);
            keys.push(wallpaper.key);
        }
    }
    (keys, ids.len() - found.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The shape of Steam's page, with made-up contents.
    fn page(ids: std::ops::Range<u32>, info: &str) -> String {
        let items: String = ids
            .map(|id| {
                format!(
                    r#"<div class="workshopItem"><a href="https://steamcommunity.com/sharedfiles/filedetails/?id={id}" class="ugc" data-appid="431960" data-publishedfileid="{id}"></a>
                    <script>Hover( "sharedfile_{id}", {{"id":"{id}","title":"data-publishedfileid=\"5\""}} );</script></div>"#
                )
            })
            .collect();
        format!(
            r#"<html><div class="workshopBrowsePagingInfo">{info}</div><div class="workshopBrowseItems">{items}</div></html>"#
        )
    }

    const NOTHING: &str = r#"<div id="no_items" class="x">No matching files were found.</div>"#;

    #[test]
    fn finds_the_profile_in_a_link() {
        let named = Some("https://steamcommunity.com/id/some_One-1".to_string());
        for text in [
            "https://steamcommunity.com/id/some_One-1",
            " http://www.SteamCommunity.com/id/some_One-1/ ",
            "steamcommunity.com/ID/some_One-1/myworkshopfiles/?appid=431960",
            "https://steamcommunity.com/id/some_One-1?l=english",
        ] {
            assert_eq!(profile_link(text), named, "{text}");
        }
        let numbered = Some("https://steamcommunity.com/profiles/76561190000000001".to_string());
        for text in [
            "76561190000000001",
            "https://steamcommunity.com/profiles/76561190000000001/",
        ] {
            assert_eq!(profile_link(text), numbered, "{text}");
        }
        for text in [
            "",
            "some_One-1",
            "https://steamcommunity.com",
            "https://steamcommunity.com/id/",
            "https://steamcommunity.com/id//x",
            "https://steamcommunity.com/id/a%2Fb",
            "https://steamcommunity.com/profiles/123",
            "https://steamcommunity.com/sharedfiles/filedetails/?id=3493548690",
            "https://steamcommunity.com.example.org/id/x",
            "https://example.org/steamcommunity.com/id/x",
            "ütf-8 is no link",
        ] {
            assert_eq!(profile_link(text), None, "{text}");
        }
    }

    #[test]
    fn reads_every_page_and_no_more() {
        let asked = Cell::new(0);
        let read = |pages: &[String]| {
            asked.set(0);
            read_all(|number| {
                asked.set(asked.get() + 1);
                Ok(pages[number as usize - 1].clone())
            })
        };
        let three = [
            page(100..130, "Showing 1-30 of 1,061 entries"),
            // Fewer than 30, as Steam can leave some out.
            page(130..155, "Showing 31-60 of 1,061 entries"),
            page(160..161, "Showing 1,061-1,061 of 1,061 entries"),
        ];
        assert_eq!(read(&three).map(|ids| ids.len()), Ok(56));
        assert_eq!(asked.get(), 3);
        // Without the line that counts them, the page after the last one ends it.
        let uncounted = [page(100..130, ""), NOTHING.to_string()];
        assert_eq!(read(&uncounted).map(|ids| ids.len()), Ok(30));
        // The same page again and again ends it too.
        let same = vec![page(100..130, "Showing 1-30 of 94 entries"); 3];
        assert_eq!(read(&same).map(|ids| ids.len()), Ok(30));
        assert_eq!(asked.get(), 2);
        assert_eq!(read(&[NOTHING.to_string()]), Ok(BTreeSet::new()));
    }

    #[test]
    fn says_why_there_is_no_list() {
        let read = |html: &str| read_all(|_| Ok(html.to_string()));
        assert_eq!(
            read(r#"<div class="profile_private_info">This profile is private.</div>"#),
            Err(FavoritesError::Private)
        );
        assert_eq!(
            read("<h3>The specified profile could not be found.</h3>"),
            Err(FavoritesError::NoProfile)
        );
        assert!(matches!(
            read("<h3>Failed loading profile data, please try again later.</h3>"),
            Err(FavoritesError::Failed(_))
        ));
        // One page that fails is enough: half a list is not told apart from a whole one.
        let failing = read_all(|number| match number {
            1 => Ok(page(100..130, "Showing 1-30 of 94 entries")),
            _ => Err("offline".to_string()),
        });
        assert_eq!(failing, Err(FavoritesError::Failed("offline".to_string())));
    }

    #[test]
    fn finds_the_installed_ones_by_their_steam_folder() {
        let ids = ["111", "222", "333", "444"].map(String::from).into();
        let known = |id, key| Known { id, key };
        let library = [
            known("111", "/steam/content/431960/111"),
            // Made from 222 and still naming it, but another wallpaper.
            known("222", "/steam/content/431960/999"),
            // A copy outside Steam, and the same one twice.
            known("333", "/copies/rain"),
            known("333", "/copies/rain again"),
            known("rain", "/own/rain"),
        ];
        let (keys, missing) = find_installed(&ids, &library);
        assert_eq!(
            keys,
            [
                "/steam/content/431960/111",
                "/copies/rain",
                "/copies/rain again"
            ]
        );
        assert_eq!(missing, 2);
    }
}
