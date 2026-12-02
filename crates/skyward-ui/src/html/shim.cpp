// litehtml's container, answered by the Rust side through `sky_cbs`, and
// the document's life as a handful of calls. Every entry point lets a C++
// exception end at the boundary rather than cross into Rust.

#include "shim.h"

#include <litehtml.h>

#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

using namespace litehtml;

namespace
{
    sky_color to_color(const web_color &c)
    {
        return sky_color{c.red, c.green, c.blue, c.alpha};
    }

    sky_rect to_rect(const position &p)
    {
        return sky_rect{static_cast<float>(p.x), static_cast<float>(p.y), static_cast<float>(p.width),
                        static_cast<float>(p.height)};
    }

    sky_rect to_rect(float x, float y, float w, float h)
    {
        return sky_rect{x, y, w, h};
    }

    sky_radius to_radius(const border_radiuses &r)
    {
        return sky_radius{float(r.top_left_x),     float(r.top_left_y),     float(r.top_right_x),
                          float(r.top_right_y),    float(r.bottom_right_x), float(r.bottom_right_y),
                          float(r.bottom_left_x),  float(r.bottom_left_y)};
    }

    void flatten(const clipping *clip, std::vector<sky_rect> &out)
    {
        std::vector<sky_rect> rev;
        for (auto c = clip; c; c = c->parent())
        {
            rev.push_back(to_rect(c->pos()));
        }
        out.insert(out.end(), rev.rbegin(), rev.rend());
    }

    sky_layer to_layer(const background_layer &l)
    {
        sky_layer out{};
        out.border_box = to_rect(l.border_box);
        out.clip_box   = to_rect(l.clip_box);
        out.origin_box = to_rect(l.origin_box);
        out.radius     = to_radius(l.border_radius);
        out.repeat     = static_cast<int>(l.repeat);
        out.is_root    = l.is_root ? 1 : 0;
        return out;
    }

    sky_borders to_borders(const borders &b)
    {
        auto one = [](const border &in) -> sky_border {
            return sky_border{float(in.width), static_cast<int>(in.style), to_color(in.color)};
        };
        sky_borders out{};
        out.left   = one(b.left);
        out.top    = one(b.top);
        out.right  = one(b.right);
        out.bottom = one(b.bottom);
        out.radius = to_radius(b.radius);
        return out;
    }

    void collect_stops(const background_layer::gradient_base &g, std::vector<sky_stop> &out)
    {
        out.reserve(g.color_points.size());
        for (const auto &p : g.color_points)
        {
            out.push_back(sky_stop{p.offset, to_color(p.color)});
        }
    }

    class sky_container final : public document_container
    {
      public:
        sky_container(const sky_cbs *cbs, void *user) :
            m_cbs(cbs),
            m_user(user)
        {
        }

        uint_ptr create_font(const font_description &descr, const document *, font_metrics *fm) override
        {
            sky_font_desc desc{};
            desc.family           = descr.family.c_str();
            desc.size             = float(descr.size);
            desc.style            = static_cast<int>(descr.style);
            desc.weight           = descr.weight;
            desc.decoration       = descr.decoration_line;
            desc.decoration_color = to_color(descr.decoration_color);
            sky_metrics metrics{};
            void       *font = m_cbs->create_font(m_user, &desc, &metrics);
            if (fm)
            {
                fm->font_size    = descr.size;
                fm->height       = metrics.height;
                fm->ascent       = metrics.ascent;
                fm->descent      = metrics.descent;
                fm->x_height     = metrics.x_height;
                fm->ch_width     = metrics.ch_width;
                fm->draw_spaces  = metrics.draw_spaces != 0;
                fm->sub_shift    = metrics.sub_shift;
                fm->super_shift  = metrics.super_shift;
            }
            return reinterpret_cast<uint_ptr>(font);
        }

        void delete_font(uint_ptr font) override
        {
            m_cbs->delete_font(m_user, reinterpret_cast<void *>(font));
        }

        pixel_t text_width(const char *text, uint_ptr font) override
        {
            return m_cbs->text_width(m_user, text, reinterpret_cast<void *>(font));
        }

        void draw_text(uint_ptr hdc, const char *text, uint_ptr font, web_color color, const position &pos,
                       const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            m_cbs->draw_text(m_user, reinterpret_cast<void *>(hdc), text, reinterpret_cast<void *>(font),
                             to_color(color), to_rect(pos), clips.data(), int(clips.size()));
        }

        pixel_t pt_to_px(float pt) const override
        {
            return m_cbs->pt_to_px(m_user, pt);
        }

        pixel_t get_default_font_size() const override
        {
            return m_cbs->default_font_size(m_user);
        }

        const char *get_default_font_name() const override
        {
            return m_cbs->default_font_name(m_user);
        }

        void draw_list_marker(uint_ptr hdc, const list_marker &marker, const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_list_marker m{};
            m.image   = marker.image.c_str();
            m.baseurl = marker.baseurl;
            m.type    = static_cast<int>(marker.marker_type);
            m.color   = to_color(marker.color);
            m.pos     = to_rect(marker.pos);
            m.index   = marker.index;
            m.font    = reinterpret_cast<void *>(marker.font);
            m_cbs->draw_list_marker(m_user, reinterpret_cast<void *>(hdc), &m, clips.data(), int(clips.size()));
        }

        void load_image(const char *src, const char *baseurl, bool) override
        {
            m_cbs->load_image(m_user, src, baseurl);
        }

        void get_image_size(const char *src, const char *baseurl, size &sz) override
        {
            float w = 0.0f;
            float h = 0.0f;
            m_cbs->image_size(m_user, src, baseurl, &w, &h);
            sz.width  = w;
            sz.height = h;
        }

        void draw_image(uint_ptr hdc, const background_layer &layer, const std::string &url,
                        const std::string &base_url, const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_layer l = to_layer(layer);
            m_cbs->draw_image(m_user, reinterpret_cast<void *>(hdc), &l, url.c_str(), base_url.c_str(), clips.data(),
                              int(clips.size()));
        }

        void draw_solid_fill(uint_ptr hdc, const background_layer &layer, const web_color &color,
                             const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_layer l = to_layer(layer);
            m_cbs->draw_solid_fill(m_user, reinterpret_cast<void *>(hdc), &l, to_color(color), clips.data(),
                                   int(clips.size()));
        }

        void draw_linear_gradient(uint_ptr hdc, const background_layer &layer,
                                  const background_layer::linear_gradient &g, const clipping *clip) override
        {
            std::vector<sky_stop> stops;
            collect_stops(g, stops);
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_layer         l = to_layer(layer);
            sky_linear_gradient grad{stops.data(), int(stops.size()), g.start.x, g.start.y, g.end.x, g.end.y};
            m_cbs->draw_linear_gradient(m_user, reinterpret_cast<void *>(hdc), &l, &grad, clips.data(),
                                        int(clips.size()));
        }

        void draw_radial_gradient(uint_ptr hdc, const background_layer &layer,
                                  const background_layer::radial_gradient &g, const clipping *clip) override
        {
            std::vector<sky_stop> stops;
            collect_stops(g, stops);
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_layer         l = to_layer(layer);
            sky_radial_gradient grad{stops.data(), int(stops.size()), g.position.x, g.position.y, g.radius.x,
                                     g.radius.y};
            m_cbs->draw_radial_gradient(m_user, reinterpret_cast<void *>(hdc), &l, &grad, clips.data(),
                                        int(clips.size()));
        }

        void draw_conic_gradient(uint_ptr hdc, const background_layer &layer,
                                 const background_layer::conic_gradient &g, const clipping *clip) override
        {
            std::vector<sky_stop> stops;
            collect_stops(g, stops);
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_layer        l = to_layer(layer);
            sky_conic_gradient grad{stops.data(), int(stops.size()), g.position.x, g.position.y, g.angle, g.radius};
            m_cbs->draw_conic_gradient(m_user, reinterpret_cast<void *>(hdc), &l, &grad, clips.data(),
                                       int(clips.size()));
        }

        void draw_borders(uint_ptr hdc, const borders &b, const position &draw_pos, bool root,
                          const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            sky_borders borders = to_borders(b);
            m_cbs->draw_borders(m_user, reinterpret_cast<void *>(hdc), &borders, to_rect(draw_pos), root ? 1 : 0,
                                clips.data(), int(clips.size()));
        }

        void draw_combobox_marker(uint_ptr hdc, const position &pos, const web_color &color,
                                  const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            m_cbs->draw_combobox_marker(m_user, reinterpret_cast<void *>(hdc), to_rect(pos), to_color(color),
                                        clips.data(), int(clips.size()));
        }

        void draw_checkbox_marker(uint_ptr hdc, const position &pos, const web_color &color,
                                  const clipping *clip) override
        {
            std::vector<sky_rect> clips;
            flatten(clip, clips);
            m_cbs->draw_checkbox_marker(m_user, reinterpret_cast<void *>(hdc), to_rect(pos), to_color(color),
                                        clips.data(), int(clips.size()));
        }

        void set_caption(const char *caption) override
        {
            m_caption = caption ? caption : "";
        }

        void set_base_url(const char *base_url) override
        {
            m_base = base_url ? base_url : "";
        }

        void link(const std::shared_ptr<document> &, const element::ptr &) override {}

        void on_anchor_click(const char *url, const element::ptr &) override
        {
            m_cbs->anchor_click(m_user, url);
        }

        void on_mouse_event(const element::ptr &, mouse_event) override {}

        void set_cursor(const char *) override {}

        void transform_text(std::string &text, text_transform tt) override
        {
            char *changed = m_cbs->transform_text(m_user, text.c_str(), static_cast<int>(tt));
            if (changed)
            {
                text = changed;
                sky_string_free(changed);
            }
        }

        void import_css(std::string &text, const std::string &url, std::string &baseurl) override
        {
            char *css  = nullptr;
            char *base = nullptr;
            m_cbs->import_css(m_user, url.c_str(), m_base.c_str(), &css, &base);
            if (css)
            {
                text = css;
                sky_string_free(css);
            }
            if (base)
            {
                baseurl = base;
                sky_string_free(base);
            }
        }

        void get_viewport(position &viewport) const override
        {
            viewport = position(0, 0, m_viewport_w, m_viewport_h);
        }

        element::ptr create_element(const char *, const string_map &, const std::shared_ptr<document> &) override
        {
            return nullptr;
        }

        void get_media_features(media_features &media) const override
        {
            media.type          = media_type_screen;
            media.width         = m_viewport_w;
            media.height        = m_viewport_h;
            media.device_width  = m_viewport_w;
            media.device_height = m_viewport_h;
            media.color         = 8;
            media.color_index   = 0;
            media.monochrome    = 0;
            media.resolution    = 96.0f * (m_scale > 0.0f ? m_scale : 1.0f);
            media.hover         = media_hover_none;
            media.any_hover     = media_hover_none;
            media.pointer       = media_pointer_coarse;
            media.any_pointer   = media_pointer_coarse;
        }

        void get_language(std::string &language, std::string &culture) const override
        {
            language = "en";
            culture  = "en";
        }

        void set_viewport(float width, float height, float scale)
        {
            m_viewport_w = width;
            m_viewport_h = height;
            m_scale      = scale;
        }

        const std::string &caption() const
        {
            return m_caption;
        }

        const std::string &base() const
        {
            return m_base;
        }


      private:
        const sky_cbs *m_cbs;
        void          *m_user;
        std::string    m_caption;
        std::string    m_base;
        float          m_viewport_w    = 0;
        float          m_viewport_h    = 0;
        float          m_scale         = 1;
    };

    sky_container *container_of(void *c)
    {
        return static_cast<sky_container *>(c);
    }

    document *doc_of(void *d)
    {
        return static_cast<document::ptr *>(d)->get();
    }
} // namespace

extern "C" {

void *sky_container_new(const sky_cbs *cbs, void *user)
{
    try
    {
        return new sky_container(cbs, user);
    } catch (...)
    {
        return nullptr;
    }
}

void sky_container_free(void *container)
{
    delete container_of(container);
}

void sky_container_set_viewport(void *container, float width, float height, float scale)
{
    if (container)
    {
        container_of(container)->set_viewport(width, height, scale);
    }
}

const char *sky_container_caption(void *container)
{
    return container ? container_of(container)->caption().c_str() : "";
}

const char *sky_container_base(void *container)
{
    return container ? container_of(container)->base().c_str() : "";
}


void *sky_doc_create(void *container, const char *html, size_t len)
{
    try
    {
        if (!container || !html)
        {
            return nullptr;
        }
        auto doc = document::createFromString(estring(std::string(html, len)), container_of(container));
        if (!doc)
        {
            return nullptr;
        }
        return new document::ptr(std::move(doc));
    } catch (...)
    {
        return nullptr;
    }
}

void sky_doc_render(void *doc, float width)
{
    try
    {
        if (doc)
        {
            doc_of(doc)->render(width);
        }
    } catch (...)
    {
    }
}

float sky_doc_height(void *doc)
{
    try
    {
        return doc ? float(doc_of(doc)->height()) : 0.0f;
    } catch (...)
    {
        return 0.0f;
    }
}

float sky_doc_width(void *doc)
{
    try
    {
        return doc ? float(doc_of(doc)->width()) : 0.0f;
    } catch (...)
    {
        return 0.0f;
    }
}

void sky_doc_draw(void *doc, void *hdc, float offset_x, float offset_y, float clip_w, float clip_h)
{
    try
    {
        if (!doc)
        {
            return;
        }
        position clip(0.0f, 0.0f, clip_w, clip_h);
        doc_of(doc)->draw(reinterpret_cast<uint_ptr>(hdc), offset_x, offset_y, &clip);
    } catch (...)
    {
    }
}

void sky_doc_mouse(void *doc, int phase, float x, float y, float client_x, float client_y)
{
    try
    {
        if (!doc)
        {
            return;
        }
        auto noop = [](const position &) {};
        switch (phase)
        {
        case 0:
            doc_of(doc)->on_lbutton_down(x, y, client_x, client_y, noop);
            break;
        case 1:
            doc_of(doc)->on_lbutton_up(x, y, client_x, client_y, noop);
            break;
        default:
            doc_of(doc)->on_mouse_over(x, y, client_x, client_y, noop);
            break;
        }
    } catch (...)
    {
    }
}

int sky_doc_link_at(void *doc, float x, float y, char *out, int cap)
{
    try
    {
        if (!doc)
        {
            return -1;
        }
        auto el = doc_of(doc)->get_over_element();
        for (auto at = el; at; at = at->parent())
        {
            const char *href = at->get_attr("href");
            if (href && *href)
            {
                const int n = int(std::strlen(href));
                if (out && cap > 0)
                {
                    const int copy = n < cap - 1 ? n : cap - 1;
                    std::memcpy(out, href, size_t(copy));
                    out[copy] = '\0';
                }
                return n;
            }
        }
        return -1;
    } catch (...)
    {
        return -1;
    }
}

void sky_doc_free(void *doc)
{
    delete static_cast<document::ptr *>(doc);
}

} // extern "C"
