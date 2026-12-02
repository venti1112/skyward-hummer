//! The browser page: the address typed, the pages gone through, and the
//! HTML laid out on the UI's typefaces and shown under the address bar.

use super::*;
use skyward_net::web::{self, Failure, Source};
use std::collections::HashMap;

/// Where the browser's page stands.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserStatus {
    /// Nothing has been opened yet.
    Idle,
    /// The page is on its way.
    Loading,
    /// The page is laid out and shows.
    Ready,
    /// The page could not be opened, and why.
    Failed(Failure),
}

/// The browser's page as the pages show it: the address, where it has
/// been, and how the page stands.
#[derive(Clone, Debug, PartialEq)]
pub struct Browser {
    /// What the address bar holds: the address typed while it is edited,
    /// and the page's own once it shows.
    pub address: String,
    /// The address the page shown was opened from.
    pub url: String,
    /// The page's own title, once it has one.
    pub title: String,
    /// The keyboard is up, typing an address.
    pub editing: bool,
    pub status: BrowserStatus,
    /// How far down the page shows, in CSS pixels.
    pub scroll: f32,
    /// The addresses opened, the oldest first, and which of them shows.
    pub history: Vec<String>,
    pub at: usize,
}

impl Default for Browser {
    fn default() -> Self {
        Browser {
            address: String::new(),
            url: String::new(),
            title: String::new(),
            editing: false,
            status: BrowserStatus::Idle,
            scroll: 0.0,
            history: Vec::new(),
            at: 0,
        }
    }
}

impl Browser {
    pub fn can_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_forward(&self) -> bool {
        self.at + 1 < self.history.len()
    }
}

impl App {
    /// Open the address typed in the address bar, or search for what it
    /// says.
    pub(super) fn browser_go(&mut self) -> Vec<Effect> {
        match web::wanted(&self.state.browser.address) {
            Some(url) => self.browser_navigate(url, true),
            None => Vec::new(),
        }
    }

    /// Open `url` in the browser, over the page shown. `record` adds it to
    /// the history gone through.
    pub(super) fn browser_navigate(&mut self, url: String, record: bool) -> Vec<Effect> {
        {
            let b = &mut self.state.browser;
            if record {
                b.history.truncate(b.at + 1);
                if b.history.last() != Some(&url) {
                    b.history.push(url.clone());
                    b.at = b.history.len() - 1;
                }
            }
            b.address = url.clone();
            b.url = url.clone();
            b.title.clear();
            b.editing = false;
            b.scroll = 0.0;
            b.status = BrowserStatus::Loading;
        }
        self.html = None;
        self.source = None;
        self.refresh();
        vec![Effect::BrowserFetch(url)]
    }

    /// Go back through the pages the browser has shown.
    pub(super) fn browser_back(&mut self) -> Vec<Effect> {
        if !self.state.browser.can_back() {
            return Vec::new();
        }
        let b = &mut self.state.browser;
        b.at -= 1;
        let url = b.history[b.at].clone();
        self.browser_navigate(url, false)
    }

    /// Go forward through them again.
    pub(super) fn browser_forward(&mut self) -> Vec<Effect> {
        if !self.state.browser.can_forward() {
            return Vec::new();
        }
        let b = &mut self.state.browser;
        b.at += 1;
        let url = b.history[b.at].clone();
        self.browser_navigate(url, false)
    }

    /// Open the page shown again.
    pub(super) fn browser_reload(&mut self) -> Vec<Effect> {
        let url = self.state.browser.url.clone();
        if url.is_empty() {
            return Vec::new();
        }
        self.browser_navigate(url, false)
    }

    /// What the runtime fetched for the browser: laid out on the next
    /// frame with the typefaces.
    pub fn browser_loaded(&mut self, source: Source) {
        self.source = Some(source);
        self.state.browser.status = BrowserStatus::Loading;
        self.refresh();
    }

    /// The page could not be opened, and why.
    pub fn browser_failed(&mut self, why: Failure) {
        self.state.browser.status = BrowserStatus::Failed(why);
        self.state.browser.editing = false;
        self.html = None;
        self.source = None;
        self.refresh();
    }

    /// Lay out what came for the browser, in the viewport it shows in:
    /// done once per fetch, as the frame is drawn.
    pub(super) fn prepare_browser(&mut self, f: &Fonts) {
        let Some(source) = self.source.take() else { return };
        let t = self.theme();
        let vp = pages::browser_viewport(&t, false);
        let scale = self.px_per_dp.max(1.0);
        let mut images = HashMap::new();
        for (url, bytes) in source.images {
            let decoded = match url.starts_with("data:") {
                true => web::data_bytes(&url),
                false => Some(bytes),
            };
            if let Some(image) = decoded.as_deref().and_then(html::Image::decode) {
                images.insert(url, image);
            }
        }
        let css: HashMap<String, String> = source.css.into_iter().collect();
        let page = html::Page::new(&source.html, &source.url, vp.w / scale, vp.h / scale, scale, f, css, images);
        match page {
            Some(page) => {
                if !page.title.is_empty() {
                    self.state.browser.title = page.title.clone();
                }
                self.html = Some(page);
                self.state.browser.status = BrowserStatus::Ready;
            }
            None => self.state.browser.status = BrowserStatus::Failed(Failure::Empty),
        }
        self.dirty = true;
    }

    /// A finger lifted on the browser's page without moving: the link under
    /// it, opened.
    pub(super) fn browser_tap(&mut self, x: f32, y: f32) -> Vec<Effect> {
        let Some(vp) = self.frame.as_ref().and_then(|fr| fr.web) else { return Vec::new() };
        let scale = self.px_per_dp.max(1.0);
        let scroll = self.state.browser.scroll;
        let (px, py) = ((x - vp.x) / scale, (y - vp.y) / scale);
        let link = self.html.as_ref().and_then(|page| page.link_at(px, py, scroll));
        match link {
            Some(url) => self.browser_navigate(url, true),
            None => Vec::new(),
        }
    }

    /// Move the browser's page `dy` CSS pixels down under a finger.
    pub(super) fn browser_scroll(&mut self, dy: f32) {
        let Some(vp) = self.frame.as_ref().and_then(|fr| fr.web) else { return };
        let scale = self.px_per_dp.max(1.0);
        let most = self.html.as_ref().map_or(0.0, |page| (page.height - vp.h / scale).max(0.0));
        let scroll = (self.state.browser.scroll + dy).clamp(0.0, most);
        if scroll != self.state.browser.scroll {
            self.state.browser.scroll = scroll;
            self.refresh_rows(vp.y.floor() as u32, (vp.y + vp.h).ceil() as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    fn source(url: &str, html: &str) -> Source {
        Source { url: url.into(), html: html.into(), css: Vec::new(), images: Vec::new() }
    }

    #[test]
    fn an_address_typed_is_fetched_and_kept_in_the_history() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Browser, W, H, PPD);
        app.frame(&f, &i);
        tap(&mut app, &f, &i, Action::BrowserEdit);
        for ch in "example.com".chars() {
            app.act(Action::Type(Cap::Char(ch)), 0);
        }
        assert_eq!(app.act(Action::Type(Cap::Enter), 0), vec![Effect::BrowserFetch("https://example.com".into())]);
        assert_eq!(app.state.browser.url, "https://example.com");
        assert_eq!(app.state.browser.history, ["https://example.com"]);
        assert_eq!(app.state.browser.status, BrowserStatus::Loading);
    }

    #[test]
    fn a_page_fetched_is_laid_out_and_a_link_on_it_opens() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Browser, W, H, PPD);
        app.browser_navigate("https://example.com/".into(), true);
        app.browser_loaded(source("https://example.com/", "<a href=\"/next\">next page</a>"));
        let vp = app.frame(&f, &i).web.expect("the browser shows a viewport");
        assert_eq!(app.state.browser.status, BrowserStatus::Ready);
        let (x, y) = (vp.x + 30.0, vp.y + 30.0);
        app.touch(Touch::Down(x, y), &f, 0);
        let fx = app.touch(Touch::Up, &f, 0);
        assert_eq!(fx, vec![Effect::BrowserFetch("https://example.com/next".into())]);
        assert_eq!(app.state.browser.history, ["https://example.com/", "https://example.com/next"]);
    }

    #[test]
    fn back_and_forward_go_through_the_pages_shown() {
        let mut app = App::new(Screen::Browser, W, H, PPD);
        app.state.browser.address = "https://a.example".into();
        app.browser_go();
        app.state.browser.address = "https://b.example".into();
        app.browser_go();
        assert_eq!(app.browser_back(), vec![Effect::BrowserFetch("https://a.example".into())]);
        assert_eq!(app.browser_forward(), vec![Effect::BrowserFetch("https://b.example".into())]);
        assert!(app.browser_forward().is_empty(), "nothing lies past the newest page");
    }

    #[test]
    fn a_page_that_could_not_be_opened_says_why() {
        let (f, i) = (fonts(), info());
        let _ = (&f, &i);
        let mut app = App::new(Screen::Browser, W, H, PPD);
        app.browser_failed(Failure::Status(404));
        assert_eq!(app.state.browser.status, BrowserStatus::Failed(Failure::Status(404)));
        let fr = app.frame(&f, &i);
        assert!(fr.web.is_some(), "the page shows where the page would");
        assert!(fr.hits.iter().any(|h| h.action == Action::BrowserReload), "it can be tried again");
    }
}


