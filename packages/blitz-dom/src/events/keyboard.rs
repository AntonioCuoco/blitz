use crate::{
    BaseDocument, node::GeneratedTextInputEvent, traversal::TreeTraverser, util::ACTION_MOD,
};
use blitz_traits::node_id::NodeId;
use blitz_traits::{
    SmolStr,
    events::{BlitzInputEvent, BlitzKeyEvent, BlitzSubmitEvent, DomEventData},
    time::Timestamp,
};
use keyboard_types::{Key, Modifiers, NamedKey};
use markup5ever::local_name;

pub(super) enum KeyboardOrTextInputEvent {
    KeyPress(BlitzKeyEvent),
    AppleStandardKeyBinding(SmolStr),
}

pub(crate) fn handle_key_or_input_event(
    doc: &mut BaseDocument,
    target: NodeId,
    event: KeyboardOrTextInputEvent,
    timestamp: Timestamp,
) {
    if let KeyboardOrTextInputEvent::KeyPress(event) = &event {
        if event.key == Key::Named(NamedKey::Tab) {
            let backwards = event.modifiers.contains(Modifiers::SHIFT);
            if backwards {
                doc.focus_prev_node_at(timestamp);
            } else {
                doc.focus_next_node_at(timestamp);
            }
            return;
        }

        // Handle copy (Ctrl+C/Cmd+C) for text selection when no text input is focused
        if event.state.is_pressed() {
            let action_mod = event.modifiers.contains(ACTION_MOD);
            if action_mod {
                if let Key::Character(c) = &event.key {
                    if c.to_lowercase() == "c" {
                        // Check if we have a text selection (and no focused text input)
                        let has_focused_text_input = doc.focus_node_id.is_some_and(|id| {
                            doc.get_node(id)
                                .and_then(|n| n.element_data())
                                .is_some_and(|e| e.text_input_data().is_some())
                        });

                        if !has_focused_text_input {
                            if let Some(text) = doc.get_selected_text() {
                                let _ = doc.shell_provider.set_clipboard_text(text);
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(node_id) = doc.focus_node_id {
        if target != node_id {
            return;
        }

        let node = &mut doc.nodes[node_id];
        let Some(element_data) = node.element_data_mut() else {
            return;
        };

        if let Some(input_data) = element_data.text_input_data_mut() {
            let generated_event = match event {
                KeyboardOrTextInputEvent::KeyPress(blitz_key_event) => input_data
                    .apply_keypress_event(
                        &mut doc.font_ctx.lock().unwrap(),
                        &mut doc.layout_ctx,
                        &*doc.shell_provider,
                        blitz_key_event,
                    ),
                KeyboardOrTextInputEvent::AppleStandardKeyBinding(command) => input_data
                    .apply_apple_standard_keybinding(
                        &mut doc.font_ctx.lock().unwrap(),
                        &mut doc.layout_ctx,
                        &*doc.shell_provider,
                        &command,
                    ),
            };

            if let Some(generated_event) = generated_event {
                doc.apply_generated_text_input_event(node_id, generated_event, timestamp);
            }
        }
    }
}

impl BaseDocument {
    pub(crate) fn apply_generated_text_input_event(
        &mut self,
        node_id: NodeId,
        event: GeneratedTextInputEvent,
        timestamp: Timestamp,
    ) {
        let node = &mut self.nodes[node_id];
        let element_data = node
            .element_data_mut()
            .expect("apply_generated_text_input_event called on a node that is not an element");
        let input_data = element_data
            .text_input_data_mut()
            .expect("apply_generated_text_input_event called on a node that is not a text input");

        match event {
            GeneratedTextInputEvent::Input => {
                let value = input_data.editor.raw_text().to_string();
                self.queue_ua_event(
                    node_id,
                    DomEventData::Input(BlitzInputEvent { value }),
                    timestamp,
                );
                self.shell_provider.request_redraw();
            }
            GeneratedTextInputEvent::Select | GeneratedTextInputEvent::PreEditChange => {
                self.shell_provider.request_redraw();
            }
            GeneratedTextInputEvent::Submit => {
                implicit_form_submission(self, node_id, timestamp);
            }
        }
    }
}

/// Implicit submission (pressing Enter in a text field):
/// <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#implicit-submission>
///
/// If the form has a default button (its first submit button in tree order) the
/// Enter key activates it, as a click would. Otherwise the form is submitted only
/// if it has no more than one
/// [field that blocks implicit submission](https://html.spec.whatwg.org/multipage/form-control-infrastructure.html#field-that-blocks-implicit-submission).
/// Either way scripts see a cancelable `submit` event first.
fn implicit_form_submission(doc: &mut BaseDocument, text_target: NodeId, timestamp: Timestamp) {
    let Some(&form_owner_id) = doc.controls_to_form.get(&text_target) else {
        return;
    };

    let default_button = TreeTraverser::new(doc).find(|id| {
        doc.controls_to_form.get(id) == Some(&form_owner_id)
            && doc.nodes[*id].element_data().is_some_and(|el| {
                el.is_submit_button()
                    || (el.name.local == local_name!("input")
                        && matches!(el.attr(local_name!("type")), Some("submit" | "image")))
            })
    });

    let submitter = match default_button {
        Some(button) => {
            // A disabled default button blocks implicit submission
            let disabled = doc.nodes[button]
                .element_data()
                .is_some_and(|el| el.attr(local_name!("disabled")).is_some());
            if disabled {
                return;
            }
            button
        }
        None => {
            let blocking_fields = doc
                .controls_to_form
                .iter()
                .filter(|(_control_id, form_id)| **form_id == form_owner_id)
                .filter_map(|(control_id, _)| doc.nodes[*control_id].element_data())
                .filter(|element_data| {
                    element_data.attr(local_name!("type")).is_some_and(|t| {
                        matches!(
                            t,
                            "text"
                                | "search"
                                | "email"
                                | "url"
                                | "tel"
                                | "password"
                                | "date"
                                | "month"
                                | "week"
                                | "time"
                                | "datetime-local"
                                | "number"
                        )
                    })
                })
                .count();
            if blocking_fields > 1 {
                return;
            }
            form_owner_id
        }
    };

    doc.queue_ua_event(
        form_owner_id,
        DomEventData::Submit(BlitzSubmitEvent { submitter }),
        timestamp,
    );
}
