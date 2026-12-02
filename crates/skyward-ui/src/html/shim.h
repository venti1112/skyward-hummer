// The C ABI between the Rust side and litehtml: a container the Rust code
// answers, and a document that is laid out and drawn through it. Nothing
// here knows of Rust; all coordinates are CSS pixels as litehtml takes
// them, and the Rust side scales them as it draws.

#ifndef SKYWARD_HTML_SHIM_H
#define SKYWARD_HTML_SHIM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct
{
    uint8_t r, g, b, a;
} sky_color;

typedef struct
{
    float x, y, w, h;
} sky_rect;

typedef struct
{
    float tl_x, tl_y, tr_x, tr_y, br_x, br_y, bl_x, bl_y;
} sky_radius;

typedef struct
{
    sky_rect   border_box;
    sky_rect   clip_box;
    sky_rect   origin_box;
    sky_radius radius;
    int        repeat;
    int        is_root;
} sky_layer;

typedef struct
{
    float     width;
    int       style;
    sky_color color;
} sky_border;

typedef struct
{
    sky_border  left, top, right, bottom;
    sky_radius  radius;
} sky_borders;

typedef struct
{
    float     offset;
    sky_color color;
} sky_stop;

typedef struct
{
    const sky_stop *stops;
    int             count;
    float           x0, y0, x1, y1;
} sky_linear_gradient;

typedef struct
{
    const sky_stop *stops;
    int             count;
    float           cx, cy, rx, ry;
} sky_radial_gradient;

typedef struct
{
    const sky_stop *stops;
    int             count;
    float           cx, cy, angle, radius;
} sky_conic_gradient;

typedef struct
{
    const char *family;
    float       size;
    int         style;
    int         weight;
    int         decoration;
    sky_color   decoration_color;
} sky_font_desc;

typedef struct
{
    float ascent;
    float descent;
    float height;
    float x_height;
    float ch_width;
    float sub_shift;
    float super_shift;
    int   draw_spaces;
} sky_metrics;

typedef struct
{
    const char *image;
    const char *baseurl;
    int         type;
    sky_color   color;
    sky_rect    pos;
    int         index;
    void       *font;
} sky_list_marker;

typedef struct
{
    int   type;
    float width, height, device_width, device_height;
    int   color, color_index, monochrome;
    float resolution;
    int   hover, any_hover, pointer, any_pointer;
} sky_media;

// Every callback is given the container's user pointer first, and the
// drawing ones the hdc handed to `sky_doc_draw`.
typedef struct
{
    void *(*create_font)(void *user, const sky_font_desc *desc, sky_metrics *metrics);
    void (*delete_font)(void *user, void *font);
    float (*text_width)(void *user, const char *text, void *font);
    void (*draw_text)(void *user, void *hdc, const char *text, void *font, sky_color color, sky_rect pos,
                      const sky_rect *clips, int nclips);
    float (*pt_to_px)(void *user, float pt);
    float (*default_font_size)(void *user);
    const char *(*default_font_name)(void *user);
    void (*draw_list_marker)(void *user, void *hdc, const sky_list_marker *marker, const sky_rect *clips, int nclips);
    void (*load_image)(void *user, const char *src, const char *baseurl);
    void (*image_size)(void *user, const char *src, const char *baseurl, float *width, float *height);
    void (*draw_image)(void *user, void *hdc, const sky_layer *layer, const char *url, const char *baseurl,
                       const sky_rect *clips, int nclips);
    void (*draw_solid_fill)(void *user, void *hdc, const sky_layer *layer, sky_color color, const sky_rect *clips,
                            int nclips);
    void (*draw_linear_gradient)(void *user, void *hdc, const sky_layer *layer, const sky_linear_gradient *gradient,
                                 const sky_rect *clips, int nclips);
    void (*draw_radial_gradient)(void *user, void *hdc, const sky_layer *layer, const sky_radial_gradient *gradient,
                                 const sky_rect *clips, int nclips);
    void (*draw_conic_gradient)(void *user, void *hdc, const sky_layer *layer, const sky_conic_gradient *gradient,
                                const sky_rect *clips, int nclips);
    void (*draw_borders)(void *user, void *hdc, const sky_borders *borders, sky_rect draw_pos, int root,
                         const sky_rect *clips, int nclips);
    void (*draw_combobox_marker)(void *user, void *hdc, sky_rect pos, sky_color color, const sky_rect *clips,
                                 int nclips);
    void (*draw_checkbox_marker)(void *user, void *hdc, sky_rect pos, sky_color color, const sky_rect *clips,
                                 int nclips);
    // Fills *text and *baseurl with strings freed by `sky_string_free`.
    // `base` is the document's own base URL, as `<base>` gave it, or empty.
    void (*import_css)(void *user, const char *url, const char *base, char **text, char **baseurl);
    // The text in the transform asked for, freed by `sky_string_free`; null
    // leaves it as it is.
    char *(*transform_text)(void *user, const char *text, int transform);
    void (*anchor_click)(void *user, const char *url);
} sky_cbs;

void sky_string_free(char *text);

void *sky_container_new(const sky_cbs *cbs, void *user);
void  sky_container_free(void *container);
void  sky_container_set_viewport(void *container, float width, float height, float scale);
// The page's title, once the document has been parsed; null before.
const char *sky_container_caption(void *container);
const char *sky_container_base(void *container);
void  *sky_doc_create(void *container, const char *html, size_t len);
void   sky_doc_render(void *doc, float width);
float  sky_doc_height(void *doc);
float  sky_doc_width(void *doc);
void   sky_doc_draw(void *doc, void *hdc, float offset_x, float offset_y, float clip_w, float clip_h);
// phase: 0 down, 1 up, 2 move. x and y are document pixels, client_x and
// client_y viewport pixels.
void sky_doc_mouse(void *doc, int phase, float x, float y, float client_x, float client_y);
// The href of the link at document point (x, y) into `out`, its length, or
// -1 if there is none.
int  sky_doc_link_at(void *doc, float x, float y, char *out, int cap);
void sky_doc_free(void *doc);

#ifdef __cplusplus
}
#endif

#endif
