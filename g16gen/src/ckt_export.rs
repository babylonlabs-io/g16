use std::path::PathBuf;

use g16ckt::{
    WireId,
    circuit::{
        CircuitContext, CircuitInput, CircuitMode, EncodeInput, StreamingMode, WiresObject,
        component_meta::ComponentMetaBuilder,
    },
};
use tracing::info;

use crate::modes::{fanout_ctr::FanoutCounter, translate::TranslationMode};

pub trait Topology<IWires, OWires>
where
    OWires: WiresObject,
{
    fn build<C: CircuitContext>(&self, ctx: &mut C, inputs: &IWires) -> OWires;
}

pub struct NoEncodeInput<I>(pub I);

impl<I: CircuitInput> CircuitInput for NoEncodeInput<I> {
    type WireRepr = I::WireRepr;

    fn allocate(&self, ctx: impl FnMut() -> WireId) -> Self::WireRepr {
        self.0.allocate(ctx)
    }

    fn collect_wire_ids(repr: &Self::WireRepr) -> Vec<WireId> {
        I::collect_wire_ids(repr)
    }
}

impl<I: CircuitInput, M: CircuitMode<WireValue = bool>> EncodeInput<M> for NoEncodeInput<I> {
    fn encode(&self, repr: &Self::WireRepr, cache: &mut M) {
        for wire in I::collect_wire_ids(repr) {
            cache.feed_wire(wire, false);
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportedCircuit {
    pub primary_input_count: usize,
    pub output_wires: Vec<WireId>,
    pub credits: Vec<u16>,
}

pub fn write_ckt<I, O, T>(path: impl Into<PathBuf>, inputs: I, topology: T) -> ExportedCircuit
where
    I: CircuitInput,
    O: WiresObject,
    T: Topology<I::WireRepr, O>,
{
    let inputs = NoEncodeInput(inputs);
    let path = path.into();

    let (primary_input_count, credits, output_wires) = compute_credits(&inputs, &topology);

    translate(
        &inputs,
        &topology,
        &path,
        primary_input_count,
        credits.clone(),
        output_wires.clone(),
    );

    ExportedCircuit {
        primary_input_count,
        output_wires,
        credits,
    }
}

fn compute_credits<I, O, T>(
    inputs: &NoEncodeInput<I>,
    topology: &T,
) -> (usize, Vec<u16>, Vec<WireId>)
where
    I: CircuitInput,
    O: WiresObject,
    T: Topology<I::WireRepr, O>,
{
    let (allocated_inputs, root_meta) = ComponentMetaBuilder::new_with_input(inputs);
    let primary_input_count = I::collect_wire_ids(&allocated_inputs).len();

    let mut metadata_mode = StreamingMode::<FanoutCounter>::MetadataPass(root_meta);
    let meta_output = topology.build(&mut metadata_mode, &allocated_inputs);
    let meta_output_wires = meta_output.to_wires_vec();

    let (mut ctx, allocated_inputs) = metadata_mode.to_root_ctx(
        FanoutCounter::new(primary_input_count),
        inputs,
        &meta_output_wires,
    );

    let output = topology.build(&mut ctx, &allocated_inputs);
    let output_wires = output.to_wires_vec();

    let (mut credits, biggest_credits_seen) = ctx.get_mut_mode().unwrap().finish();
    info!(
        "Credits pass complete; max credits: {}",
        biggest_credits_seen
    );

    for output_wire in &output_wires {
        if let Some(slot) = credits.get_mut(output_wire.0) {
            *slot = 0;
        }
    }

    (primary_input_count, credits, output_wires)
}

fn translate<I, O, T>(
    inputs: &NoEncodeInput<I>,
    topology: &T,
    path: &PathBuf,
    primary_input_count: usize,
    credits: Vec<u16>,
    output_wires: Vec<WireId>,
) where
    I: CircuitInput,
    O: WiresObject,
    T: Topology<I::WireRepr, O>,
{
    let (allocated_inputs, root_meta) = ComponentMetaBuilder::new_with_input(inputs);
    let mut metadata_mode = StreamingMode::<TranslationMode>::MetadataPass(root_meta);

    let meta_output = topology.build(&mut metadata_mode, &allocated_inputs);
    let meta_output_wires = meta_output.to_wires_vec();

    let (mut ctx, allocated_inputs) = metadata_mode.to_root_ctx(
        TranslationMode::new(
            credits,
            path.clone(),
            primary_input_count as u64,
            output_wires.clone(),
        ),
        inputs,
        &meta_output_wires,
    );

    let output = topology.build(&mut ctx, &allocated_inputs);
    let output_wires_run = output.to_wires_vec();
    assert_eq!(output_wires_run, output_wires);

    ctx.get_mut_mode().unwrap().finish();
    info!("Wrote circuit to {}", path.display());
}
