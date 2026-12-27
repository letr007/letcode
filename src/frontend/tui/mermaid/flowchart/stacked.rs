use super::{
    HashMap, MermaidRouteGrid, MermaidSourceSpan, canvas, ir, mermaid_label_width,
    mermaid_node_height, mermaid_node_width, mermaid_route_glyph, place_multiline_label,
    render_node_with_height,
};

struct SideRoute<'a> {
    edge: &'a ir::MermaidEdge,
    from: usize,
    to: usize,
    exit: usize,
    entry: usize,
    lane: usize,
}

pub(super) fn layout(
    graph: &ir::MermaidGraph,
    width: usize,
    layers: &[Vec<String>],
) -> Option<canvas::MermaidCanvas> {
    let nodes = layers.iter().flatten().collect::<Vec<_>>();
    let index = nodes
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect::<HashMap<_, _>>();
    let box_width = nodes
        .iter()
        .map(|id| mermaid_node_width(&graph.nodes[*id]))
        .max()?;
    let mut direct = vec![None; nodes.len()];
    let mut ports = vec![[0, 0]; nodes.len()];
    let mut sides = Vec::new();
    let mut label_width = 0;
    let mut center_extent = box_width;
    for edge in &graph.edges {
        let from = index[edge.from.as_str()];
        let to = index[edge.to.as_str()];
        if from + 1 == to && direct[from].is_none() {
            if let Some(label) = &edge.label {
                center_extent =
                    center_extent.max(box_width / 2 + 2 + mermaid_label_width(&label.text));
            }
            direct[from] = Some(edge);
            continue;
        }
        if let Some(label) = &edge.label {
            label_width = label_width.max(mermaid_label_width(&label.text) + 1);
        }
        let side = usize::from(edge.label.is_some());
        let exit = ports[from][side];
        ports[from][side] += 1;
        let entry = ports[to][side];
        ports[to][side] += 1;
        sides.push(SideRoute {
            edge,
            from,
            to,
            exit,
            entry,
            lane: 0,
        });
    }

    let mut lanes = [Vec::new(), Vec::new()];
    sides.sort_by_key(|route| route.from.min(route.to));
    for route in &mut sides {
        let tracks = &mut lanes[usize::from(route.edge.label.is_some())];
        let first = route.from.min(route.to);
        let last = route.from.max(route.to);
        route.lane = tracks
            .iter()
            .position(|&end| end < first)
            .unwrap_or(tracks.len());
        if route.lane == tracks.len() {
            tracks.push(last);
        } else {
            tracks[route.lane] = last;
        }
    }
    let left = lanes[0].len() * 2;
    let right = left + center_extent.max(box_width + label_width);
    if right + lanes[1].len() * 2 > width {
        return None;
    }
    let mut canvas = canvas::MermaidCanvas {
        rows: Vec::new(),
        labels: Vec::new(),
    };
    let mut origins = Vec::new();
    let center = left + box_width / 2;
    let mut row = 0;
    for (i, id) in nodes.iter().enumerate() {
        let node = &graph.nodes[*id];
        let col = center - mermaid_node_width(node) / 2;
        let height = mermaid_node_height(node).max(ports[i][0].max(ports[i][1]) + 2);
        if !super::super::render_line_count_within_limits(row + height) {
            return None;
        }
        let starts = ports[i].map(|count| row + 1 + (height - 2 - count) / 2);
        origins.push((col, col + mermaid_node_width(node), starts));
        render_node_with_height(&mut canvas, node, row, col, height);
        row += height;
        if let Some(edge) = direct[i] {
            if let Some(label) = &edge.label {
                place_multiline_label(
                    &mut canvas,
                    row + 1,
                    center + 2,
                    &label.text,
                    MermaidSourceSpan::new(label.start, label.end),
                );
            }
            let line = stroke(edge.style, '│');
            canvas.put(center, row, if edge.reverse_arrow { '▲' } else { line });
            canvas.put(center, row + 1, line);
            canvas.put(center, row + 2, if edge.arrow { '▼' } else { line });
            row += 3;
        } else {
            row += 1;
        }
    }

    for route in sides {
        let edge = route.edge;
        let (from_left, from_right, start) = origins[route.from];
        let (to_left, to_right, end) = origins[route.to];
        let (source, target, col, arrow) = if edge.label.is_some() {
            (from_right, to_right, right + 1 + route.lane * 2, '◀')
        } else {
            (from_left - 1, to_left - 1, left - 2 - route.lane * 2, '▶')
        };
        let side = usize::from(edge.label.is_some());
        let a = start[side] + route.exit;
        let b = end[side] + route.entry;
        let mut path = MermaidRouteGrid::new();
        path.connect((source, a), (col, a));
        path.connect((col, a), (col, b));
        path.connect((col, b), (target, b));
        for (&(x, y), &mask) in path.iter() {
            // Each port owns a row and overlapping lanes own distinct columns, so contacts are crossings.
            let glyph = match canvas.rows[y].get(x) {
                Some(canvas::MermaidCell::Char(_)) => '╪',
                _ => stroke(edge.style, mermaid_route_glyph(mask)),
            };
            canvas.put(x, y, glyph);
        }
        if edge.reverse_arrow {
            canvas.put(source, a, arrow);
        }
        if edge.arrow {
            canvas.put(target, b, arrow);
        }
        if let Some(label) = &edge.label {
            place_multiline_label(
                &mut canvas,
                a,
                left + box_width + 1,
                &label.text,
                MermaidSourceSpan::new(label.start, label.end),
            );
        }
    }
    Some(canvas)
}

fn stroke(style: ir::MermaidEdgeStyle, glyph: char) -> char {
    match (style, glyph) {
        (ir::MermaidEdgeStyle::Dashed, '─') => '╌',
        (ir::MermaidEdgeStyle::Dashed, '│') => '╎',
        (ir::MermaidEdgeStyle::Thick, '─') => '═',
        (ir::MermaidEdgeStyle::Thick, '│') => '║',
        _ => glyph,
    }
}
