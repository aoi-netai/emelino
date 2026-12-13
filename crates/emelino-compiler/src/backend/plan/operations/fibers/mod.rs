use super::*;

pub(in crate::backend::plan) fn string_behavior(
    op: crate::contract::ir::FiberOp,
) -> StringBehavior {
    match op {
        crate::contract::ir::FiberOp::CauseToString => cause_to_string::string_behavior(),
        crate::contract::ir::FiberOp::Scope { .. }
        | crate::contract::ir::FiberOp::Fork
        | crate::contract::ir::FiberOp::Deferred
        | crate::contract::ir::FiberOp::Join
        | crate::contract::ir::FiberOp::Await { .. }
        | crate::contract::ir::FiberOp::Interrupt
        | crate::contract::ir::FiberOp::Attempt { .. }
        | crate::contract::ir::FiberOp::Complete
        | crate::contract::ir::FiberOp::DeferredAwait
        | crate::contract::ir::FiberOp::Semaphore
        | crate::contract::ir::FiberOp::Queue
        | crate::contract::ir::FiberOp::Acquire
        | crate::contract::ir::FiberOp::TryAcquire
        | crate::contract::ir::FiberOp::Release
        | crate::contract::ir::FiberOp::Available
        | crate::contract::ir::FiberOp::Offer
        | crate::contract::ir::FiberOp::Take
        | crate::contract::ir::FiberOp::TryOffer
        | crate::contract::ir::FiberOp::QueuePoll
        | crate::contract::ir::FiberOp::Size
        | crate::contract::ir::FiberOp::Close
        | crate::contract::ir::FiberOp::Poll
        | crate::contract::ir::FiberOp::CauseKind { .. }
        | crate::contract::ir::FiberOp::CauseRaise => StringBehavior::default(),
    }
}

pub(in crate::backend::plan) mod cause_to_string;
