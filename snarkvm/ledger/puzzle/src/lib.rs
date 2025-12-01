// Copyright (c) 2019-2025 ZPN Inc.
// This file is part of the snarkOS library.

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at:

// http://www.apache.org/licenses/LICENSE-2.0

// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

#![allow(unsafe_code)]
#![allow(clippy::too_many_arguments)]
#![warn(clippy::cast_possible_truncation)]

mod partial_solution;
pub use partial_solution::*;

mod solution;
pub use solution::*;

mod solution_id;
pub use solution_id::*;

mod solutions;
pub use solutions::*;

#[macro_use]
extern crate tracing;

use console::{
    account::Address,
    algorithms::Sha3_256,
    collections::kary_merkle_tree::KaryMerkleTree,
    prelude::{
        Network,
        Result,
        anyhow,
        bail,
        cfg_into_iter,
        cfg_iter,
        cfg_keys,
        cfg_values,
        ensure,
        has_duplicates,
    },
};

use aleo_std::prelude::*;
use core::num::NonZeroUsize;
use indexmap::IndexMap;
#[cfg(feature = "locktick")]
use locktick::parking_lot::RwLock;
use lru::LruCache;
#[cfg(not(feature = "locktick"))]
use parking_lot::RwLock;
use rand::SeedableRng;
use rand_chacha::ChaChaRng;

use std::sync::{Arc, Mutex, Condvar, OnceLock};

static INITIALIZE_SOC: OnceLock<Arc<DevicePool>> = OnceLock::new();

#[cfg(not(feature = "serial"))]
use rayon::prelude::*;

use libc::{c_int, c_uint, c_void};
use rayon::iter::IntoParallelIterator;
use sha2::Sha256;
use blake2::Digest;
use dusk_bls12_381::{hash_to_curve::HashToField, BlsScalar as Scalar, G1Affine, G1Projective};
use std::ops::{Mul, MulAssign};

#[derive(PartialEq, Debug, Clone, Copy)]
#[repr(u32)]
pub enum Operate {
    MulSub,
    MulAdd,
    MulMul,
    Reserved,
    ADD,
    SUB,
    MUL,
    Null,
}
extern "C" {
    pub static NTT_SIZE_MIN: c_uint;
    pub static NTT_SIZE_MAX: c_uint;
    pub static MAX_POW_MSM: c_uint;
    // pub static DDR_BANK_MAP: c_uint;
}

#[link(name = "pzk_sdk_static", kind = "static")]
// #[link(name = "pzk_sdk")]
extern "C" {
    /// Used for soc_mul_mod operations, defined some supported operations.
    fn pipezk_mul_mod(
        op: Operate,
        coeffs_a: *const c_void,
        coeffs_b: *const c_void,
        coeffs_c: *const c_void,
        coeffs_out: *mut c_void,
        log_domain_size: u32,
    ) -> c_int;
    fn pipezk_fft(coeffs: *mut c_void, log_domain_size: u32) -> c_int;
    fn pipezk_ifft(coeffs: *mut c_void, log_domain_size: u32) -> c_int;
    fn pipezk_coset_fft(coeffs: *mut c_void, log_domain_size: u32) -> c_int;
    fn transform_points2multichips(base: *const c_void, log_domain_size: u32);
    fn pipezk_msm(
        scalars: *const c_void,
        points: *const c_void,
        point_out: *mut c_void,
        point_out_size: u32,
        log_domain_size: u32,
        p_update: bool,
    ) -> c_int;

    fn pipezk_fast_coin_transform_points2chips(coeffs: *const c_void, base: *const c_void);

    fn pipezk_fast_coin_flow(
        chip_id: u8,
        nonce: *mut c_void,
        nonce_len: u64,
        msm_ret: *mut c_void,
    ) -> c_int;
}

/// The arity of the Merkle tree.
const ARITY: u8 = 8;
/// The size of the cache.
const CACHE_SIZE: usize = 1 << 10;

/// The Merkle tree for the puzzle.
type MerkleTree = KaryMerkleTree<Sha3_256, Sha3_256, 9, { ARITY }>;

/// The puzzle trait.
pub trait PuzzleTrait<N: Network>: Send + Sync {
    /// Initializes a new instance of the puzzle.
    fn new() -> Self
    where
        Self: Sized;

    /// Returns the leaves for the puzzle, given the epoch hash and seeded RNG.
    fn to_leaves(&self, epoch_hash: N::BlockHash, rng: &mut ChaChaRng) -> Result<Vec<Vec<bool>>>;

    /// Returns the batches of leaves for the puzzle, given the epoch hash and seeded RNGs.
    fn to_all_leaves(&self, epoch_hash: N::BlockHash, rngs: Vec<ChaChaRng>) -> Result<Vec<Vec<Vec<bool>>>>;
}

pub struct DevicePool {
    devices: Mutex<Vec<usize>>,
    condvar: Condvar,
}

impl DevicePool {
    pub fn new(devices: Vec<usize>) -> Self {
        Self {
            devices: Mutex::new(devices),
            condvar: Condvar::new(),
        }
    }

    pub fn acquire(&self) -> usize {
        let mut guard = self.devices.lock().unwrap();
        loop {
            if let Some(device) = guard.pop() {
                return device;
            }
            guard = self.condvar.wait(guard).unwrap();
        }
    }

    pub fn try_acquire(&self) -> Option<usize> {
        let mut guard = self.devices.lock().unwrap();
        guard.pop()
    }

    pub fn release(&self, device: usize) {
        let mut guard = self.devices.lock().unwrap();
        guard.push(device);
        self.condvar.notify_one();
    }
}

#[derive(Clone)]
pub struct Puzzle<N: Network> {
    /// The core puzzle.
    inner: Arc<dyn PuzzleTrait<N>>,
    /// The LRU cache of solution IDs to proof targets.
    proof_target_cache: Arc<RwLock<LruCache<SolutionID<N>, u64>>>,
}

impl<N: Network> Puzzle<N> {
    /// Initializes a new puzzle instance.
    pub fn new<P: PuzzleTrait<N> + 'static>() -> Self {
        Self {
            inner: Arc::new(P::new()),
            proof_target_cache: Arc::new(RwLock::new(LruCache::new(NonZeroUsize::new(CACHE_SIZE).unwrap()))),
        }
    }

    /// Returns the Merkle leaves for the puzzle, given the solution.
    pub fn get_leaves(&self, solution: &PartialSolution<N>) -> Result<Vec<Vec<bool>>> {
        // Initialize a seeded random number generator.
        let mut rng = ChaChaRng::seed_from_u64(*solution.id());
        // Output the leaves.
        self.inner.to_leaves(solution.epoch_hash(), &mut rng)
    }

    /// Returns each of the Merkle leaves for the puzzle, given the solutions.
    pub fn get_all_leaves(&self, solutions: &PuzzleSolutions<N>) -> Result<Vec<Vec<Vec<bool>>>> {
        // Ensure all of the solutions are for the same epoch.
        ensure!(
            cfg_values!(solutions).all(|solution| solution.epoch_hash() == solutions[0].epoch_hash()),
            "The solutions are for different epochs"
        );
        // Construct the RNGs.
        let rngs = cfg_keys!(solutions).map(|solution_id| ChaChaRng::seed_from_u64(**solution_id)).collect::<Vec<_>>();
        // Output the leaves.
        self.inner.to_all_leaves(solutions[0].epoch_hash(), rngs)
    }

    /// Returns the proof target given the solution.
    pub fn get_proof_target(&self, solution: &Solution<N>) -> Result<u64> {
        // Calculate the proof target.
        let proof_target = self.get_proof_target_unchecked(solution)?;
        // Ensure the proof target matches the expected proof target.
        ensure!(solution.target() == proof_target, "The proof target does not match the expected proof target");
        // Return the proof target.
        Ok(proof_target)
    }

    /// Returns the proof target given the solution.
    ///
    /// Note: This method does **not** check the proof target against the expected proof target.
    pub fn get_proof_target_unchecked(&self, solution: &Solution<N>) -> Result<u64> {
        // Calculate the proof target.
        self.get_proof_target_from_partial_solution(solution.partial_solution())
    }

    /// Returns the proof target given the partial solution.
    pub fn get_proof_target_from_partial_solution(&self, partial_solution: &PartialSolution<N>) -> Result<u64> {
        // If the proof target is in the cache, then return it.
        if let Some(proof_target) = self.proof_target_cache.write().get(&partial_solution.id()) {
            return Ok(*proof_target);
        }

        // Construct the leaves of the Merkle tree.
        let leaves = self.get_leaves(partial_solution)?;
        // Get the proof target.
        let proof_target = Self::leaves_to_proof_target(&leaves, false)?;

        // Insert the proof target into the cache.
        self.proof_target_cache.write().put(partial_solution.id(), proof_target);
        // Return the proof target.
        Ok(proof_target)
    }

    /// Returns the proof target given the partial solution.
    pub fn get_proof_target_from_partial_solution_for_prover(&self, partial_solution: &PartialSolution<N>) -> Result<u64> {
        // If the proof target is in the cache, then return it.
        if let Some(proof_target) = self.proof_target_cache.write().get(&partial_solution.id()) {
            return Ok(*proof_target);
        }

        // Construct the leaves of the Merkle tree.
        let leaves = self.get_leaves(partial_solution)?;
        // Get the proof target.
        let proof_target = Self::leaves_to_proof_target(&leaves, true)?;

        // Insert the proof target into the cache.
        self.proof_target_cache.write().put(partial_solution.id(), proof_target);
        // Return the proof target.
        Ok(proof_target)
    }

    /// Returns the proof targets given the solutions.
    pub fn get_proof_targets(&self, solutions: &PuzzleSolutions<N>) -> Result<Vec<u64>> {
        // Initialize the list of proof targets.
        let mut targets = vec![0u64; solutions.len()];

        // Initialize a list of solutions that need to be computed for the proof target.
        let mut to_compute = Vec::new();
        // Iterate over the solutions.
        for (i, (id, solution)) in solutions.iter().enumerate() {
            // Check if the proof target is in the cache.
            match self.proof_target_cache.write().get(id) {
                // If the proof target is in the cache, then store it.
                Some(proof_target) => {
                    // Ensure that the proof target matches the expected proof target.
                    ensure!(
                        solution.target() == *proof_target,
                        "The proof target does not match the cached proof target"
                    );
                    targets[i] = *proof_target
                }
                // Otherwise, add it to the list of solutions that need to be computed.
                None => to_compute.push((i, id, *solution)),
            }
        }

        if !to_compute.is_empty() {
            // Construct the solutions object for those that need to be computed.
            let solutions_subset = PuzzleSolutions::new(to_compute.iter().map(|(_, _, solution)| *solution).collect())?;
            // Construct the leaves of the Merkle tree.
            let leaves = self.get_all_leaves(&solutions_subset)?;
            // Construct the Merkle roots and truncate them to a u64.
            let targets_subset = cfg_iter!(leaves)
                .zip(cfg_iter!(solutions_subset))
                .map(|(leaves, (solution_id, solution))| {
                    // Get the proof target.
                    let proof_target = Self::leaves_to_proof_target(leaves, false)?;
                    // Ensure that the proof target matches the expected proof target.
                    ensure!(
                        solution.target() == proof_target,
                        "The proof target does not match the computed proof target"
                    );
                    // Insert the proof target into the cache.
                    self.proof_target_cache.write().put(*solution_id, proof_target);
                    // Return the proof target.
                    Ok((solution_id, proof_target))
                })
                .collect::<Result<IndexMap<_, _>>>()?;

            // Recombine the proof targets.
            for (i, id, _) in &to_compute {
                targets[*i] = targets_subset[id];
            }
        }

        // Return the proof targets.
        Ok(targets)
    }

    /// Returns the combined proof target of the solutions.
    pub fn get_combined_proof_target(&self, solutions: &PuzzleSolutions<N>) -> Result<u128> {
        self.get_proof_targets(solutions)?.into_iter().try_fold(0u128, |combined, proof_target| {
            combined.checked_add(proof_target as u128).ok_or_else(|| anyhow!("Combined proof target overflowed"))
        })
    }

    /// Returns a solution to the puzzle.
    pub fn prove(
        &self,
        epoch_hash: N::BlockHash,
        address: Address<N>,
        counter: u64,
        minimum_proof_target: Option<u64>,
    ) -> Result<Solution<N>> {
        // Construct the partial solution.
        let partial_solution = PartialSolution::new(epoch_hash, address, counter)?;
        // Compute the proof target.
        let proof_target = self.get_proof_target_from_partial_solution_for_prover(&partial_solution)?;
        // Check that the minimum proof target is met.
        if let Some(minimum_proof_target) = minimum_proof_target {
            debug!("Found a candidate Solution '{}' (Proof Target {proof_target} vs Minimum Proof Target {minimum_proof_target})", partial_solution.id());

            if proof_target < minimum_proof_target {
                bail!("Solution was below the minimum proof target ({proof_target} < {minimum_proof_target})")
            }
        }

        // Construct the solution.
        Ok(Solution::new(partial_solution, proof_target))
    }

    /// Returns `Ok(())` if the solution is valid.
    pub fn check_solution(
        &self,
        solution: &Solution<N>,
        expected_epoch_hash: N::BlockHash,
        expected_proof_target: u64,
    ) -> Result<()> {
        // Ensure the epoch hash matches.
        if solution.epoch_hash() != expected_epoch_hash {
            bail!(
                "Solution does not match the expected epoch hash (found '{}', expected '{expected_epoch_hash}')",
                solution.epoch_hash()
            )
        }
        // Ensure the solution is greater than or equal to the expected proof target.
        let proof_target = self.get_proof_target(solution)?;
        if proof_target < expected_proof_target {
            bail!("Solution does not meet the proof target requirement ({proof_target} < {expected_proof_target})")
        }
        Ok(())
    }

    /// ATTENTION: This function will update the target if the solution target is different from the calculated one.
    /// Returns `Ok(())` if the solution is valid.
    pub fn check_solution_mut(
        &self,
        solution: &mut Solution<N>,
        expected_epoch_hash: N::BlockHash,
        expected_proof_target: u64,
    ) -> Result<()> {
        // Ensure the epoch hash matches.
        if solution.epoch_hash() != expected_epoch_hash {
            bail!(
                "Solution does not match the expected epoch hash (found '{}', expected '{expected_epoch_hash}')",
                solution.epoch_hash()
            )
        }
        // Calculate the proof target of the solution.
        let proof_target = self.get_proof_target_unchecked(solution)?;

        // Set the target with the newly calculated proof target value.
        solution.target = proof_target;

        // Ensure the solution is greater than or equal to the expected proof target.
        if proof_target < expected_proof_target {
            bail!("Solution does not meet the proof target requirement ({proof_target} < {expected_proof_target})")
        }
        Ok(())
    }

    /// Returns `Ok(())` if the solutions are valid.
    pub fn check_solutions(
        &self,
        solutions: &PuzzleSolutions<N>,
        expected_epoch_hash: N::BlockHash,
        expected_proof_target: u64,
    ) -> Result<()> {
        let timer = timer!("Puzzle::verify");

        // Ensure the solutions are not empty.
        ensure!(!solutions.is_empty(), "The solutions are empty");
        // Ensure the number of solutions does not exceed `MAX_SOLUTIONS`.
        if solutions.len() > N::MAX_SOLUTIONS {
            bail!("Exceed the maximum number of solutions ({} > {})", solutions.len(), N::MAX_SOLUTIONS)
        }
        // Ensure the solution IDs are unique.
        if has_duplicates(solutions.solution_ids()) {
            bail!("The solutions contain duplicate solution IDs");
        }
        lap!(timer, "Perform initial checks");

        // Ensure the epoch hash matches.
        cfg_iter!(solutions).try_for_each(|(solution_id, solution)| {
            if solution.epoch_hash() != expected_epoch_hash {
                bail!("Solution '{solution_id}' did not match the expected epoch hash (found '{}', expected '{expected_epoch_hash}')", solution.epoch_hash())
            }
            Ok(())
        })?;
        lap!(timer, "Verify each epoch hash matches");

        // Ensure the solutions meet the proof target requirement.
        cfg_into_iter!(self.get_proof_targets(solutions)?).enumerate().try_for_each(|(i, proof_target)| {
            if proof_target < expected_proof_target {
                bail!(
                    "Solution '{:?}' did not meet the proof target requirement ({proof_target} < {expected_proof_target})",
                    solutions.get_index(i).map(|(id, _)| id)
                )
            }
            Ok(())
        })?;
        finish!(timer, "Verify each solution");
        Ok(())
    }

    /// A helper function that takes leaves of a Merkle tree and returns the proof target.
    fn leaves_to_proof_target(leaves: &[Vec<bool>], ret: bool) -> Result<u64> {
        // Initialize soc
        let device_pool = INITIALIZE_SOC.get_or_init(|| {
            let devices = Self::get_config_int("Run", "pipezk_visible_devices");
            debug!("SOC: available devices: {:?}", devices);

            debug!("SOC: initializing DDR ...");
            let alpha = Self::string_to_bls_scalar("ab1x3tdcqk3nh54gs528ua89vewylzzm54wxn4mq5y5eflj33sjn5fqt3fpcx");
            let s = "FCFA7B65-EDE8-4065-8894-C338DEB6DC0B-FF48D686-1E38-4783-AD23-0E3B917BA246666";
            let bytes: [u8; 76] = Self::string_to_bytes_76(s);

            Self::update_chip_data(&alpha, &bytes);
            debug!("SOC: DDR initialized");

            Arc::new(DevicePool::new(devices))
        });

        // Construct the Merkle tree.
        let merkle_tree = MerkleTree::new(&Sha3_256::default(), &Sha3_256::default(), leaves)?;
        // Retrieve the Merkle tree root.
        let root = merkle_tree.root().0.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>();

        let nonce = (0..100)
        .map(|_| Self::string_to_bls_scalar(&root))
        .collect::<Vec<_>>();

        // Compute in Soc
        let device_id = if ret {
            match device_pool.try_acquire() {
                Some(id) => id,
                None => {
                    // debug!("SOC: no available device, returning u64::0 immediately");
                    return Ok(0u64);
                }
            }
        } else {
            device_pool.acquire()
        };
        debug!("SOC: assign No.{} to compute a target point ...", device_id);
        let g1 = Self::compute_point(device_id as u8, &nonce);
        let mut g1_hashed = [0u8; 8];
        g1_hashed.copy_from_slice(&Sha256::digest(&g1.to_raw_bytes()).as_slice()[9..17]);
        device_pool.release(device_id);

        // Truncate to an u64.
        match u64::from_le_bytes(g1_hashed) {
            0 => {
                debug!("SOC: No.{} computed a target point => {}", device_id, u64::MAX);
                Ok(u64::MAX)
            }
            value => {
                debug!("SOC: No.{} computed a target point => {}", device_id, u64::MAX / value);
                Ok(u64::MAX / value)
            }
        }
    }

    pub fn pipezk_mul_mod_rust<Scalar>(
        coeffs_a: &[Scalar],
        coeffs_b: &[Scalar],
        coeffs_c: &[Scalar],
        coeffs_out: &mut [Scalar],
        op: Operate,
    ) {
        if coeffs_a.len() != coeffs_b.len() {
            println!("input len is not equal, please check!");
        }

        let next_size = coeffs_a.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            pipezk_mul_mod(
                op,
                coeffs_a.as_ptr() as *mut c_void,
                coeffs_b.as_ptr() as *mut c_void,
                coeffs_c.as_ptr() as *mut c_void,
                coeffs_out.as_mut_ptr() as *mut c_void,
                log_domain_size,
            );
        }
    }

    pub fn pipezk_fft_rust<Scalar>(coeffs: &mut [Scalar]) -> Result<u8, &str> {
        let next_size = coeffs.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            if log_domain_size < NTT_SIZE_MIN || log_domain_size > NTT_SIZE_MAX {
                println!("The length of coeffs is not supported! Please check!");
                return Err("MismatchedPolyLen");
            }
            pipezk_fft(coeffs.as_mut_ptr() as *mut c_void, log_domain_size);
        }
        Ok(0)
    }

    pub fn pipezk_ifft_rust<Scalar>(coeffs: &mut [Scalar]) -> Result<u8, &str> {
        let next_size = coeffs.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            if log_domain_size < NTT_SIZE_MIN || log_domain_size > NTT_SIZE_MAX {
                println!("The length of coeffs is not supported! Please check!");
                return Err("MismatchedPolyLen");
            }
            pipezk_ifft(coeffs.as_mut_ptr() as *mut c_void, log_domain_size);
        }
        Ok(0)
    }

    pub fn pipezk_coset_fft_rust<Scalar>(coeffs: &mut [Scalar]) -> Result<u8, &str> {
        let next_size = coeffs.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            if log_domain_size < NTT_SIZE_MIN || log_domain_size > NTT_SIZE_MAX {
                println!("The length of coeffs is not supported! Please check!");
                return Err("MismatchedPolyLen");
            }
            pipezk_coset_fft(coeffs.as_mut_ptr() as *mut c_void, log_domain_size);
        }
        Ok(0)
    }

    pub fn transform_points2multichips_rust<G1>(base: &[G1]) -> Result<u8, &str> {
        let next_size = base.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            transform_points2multichips(base.as_ptr() as *const c_void, log_domain_size);
        }
        Ok(0)
    }
    pub fn pipezk_fast_coin_flow_rust<'a, Scalar, G1>(
        chip_id: u8,
        nonce: &[Scalar],
        msm_ret: &'a mut [G1],
    ) -> Result<u8, &'a str> {
        assert!(10 <= msm_ret.len());
        unsafe {
            pipezk_fast_coin_flow(
                chip_id,
                nonce.as_ptr() as *mut c_void,
                nonce.len() as u64,
                msm_ret.as_mut_ptr() as *mut c_void,
            );
        }

        Ok(0)
    }

    pub fn pipezk_fast_coin_transform_points2chips_rust<'a, Scalar, G1>(
        coeffs: &[Scalar],
        base: &'a [G1],
    ) -> Result<u8, &'a str> {
        let ntt_log_domain_size = coeffs.len().next_power_of_two().trailing_zeros();
        let msm_log_domain_size = base.len().next_power_of_two().trailing_zeros();
        assert_eq!(ntt_log_domain_size, 26);
        assert_eq!(msm_log_domain_size, 25);
        unsafe {
            pipezk_fast_coin_transform_points2chips(
                coeffs.as_ptr() as *const c_void,
                base.as_ptr() as *const c_void,
            );
        }
        Ok(0)
    }

    pub fn pipezk_msm_rust<'a, Scalar, G1>(
        scalars: &[Scalar],
        points: &[G1],
        point_out: &'a mut [G1],
        p_update: bool,
    ) -> Result<u8, &'a str> {
        let next_size = scalars.len().next_power_of_two();
        let log_domain_size = next_size.trailing_zeros();
        unsafe {
            pipezk_msm(
                scalars.as_ptr() as *const c_void,
                points.as_ptr() as *const c_void,
                point_out.as_mut_ptr() as *mut c_void,
                point_out.len() as u32,
                log_domain_size,
                p_update,
            );
        }
        Ok(0)
    }

    pub fn get_config(section: &str, name: &str) -> String {
        use ini::Ini;
        use std::env;
        use std::path::PathBuf;
        let parameter_f = env::var_os("PIPEZK_CONF_FILE")
            .unwrap_or("./pipezk_conf.ini".into())
            .into_string()
            .unwrap();
        let cargo_env = env::var("CARGO_MANIFEST_DIR");
        let manifest_dir = if PathBuf::from(parameter_f.clone()).is_file() {
            PathBuf::from(parameter_f)
        } else if cargo_env.is_ok()
            && PathBuf::from(cargo_env.as_ref().unwrap())
                .join("../pipezk_conf.ini")
                .is_file()
        {
            PathBuf::from(cargo_env.unwrap()).join("../pipezk_conf.ini")
        } else {
            env::current_dir().unwrap().join("./pipezk_conf.ini")
        };

        let conf = Ini::load_from_file(manifest_dir).unwrap();

        let section = conf.section(Some(section)).unwrap();
        section
            .get(name)
            .expect(&format!("{:?}.{:?}", section, name))
            .to_string()
    }

    pub fn get_config_int(section: &str, name: &str) -> Vec<usize> {
        let conf_string = Self::get_config(section, name);
        let split = conf_string.split(',').collect::<Vec<&str>>();
        let config_vec = split
            .iter()
            .map(|x| x.parse::<usize>().unwrap())
            .collect::<Vec<usize>>();
        config_vec
    }

    fn fast_generate_point(s: &Scalar, power_n: usize) -> Vec<G1Projective> {
        let g = G1Affine::generator();
        let mut powers_of_scalar = Vec::with_capacity(1usize << power_n);
        let mut pow_s = Scalar::one();
        for _ in 0..powers_of_scalar.capacity() {
            powers_of_scalar.push(pow_s);
            pow_s.mul_assign(s);
        }
        powers_of_scalar.iter().map(|s| g * s).collect()
    }

    pub fn hash_to_coefficients(input: &[u8], num_coefficients: u128) -> Vec<Scalar> {
        // Hash the input.
        let hash = blake2::Blake2s256::digest(input);
        // Hash with a counter and return the coefficients.
        (0..num_coefficients)
            .into_par_iter()
            .map(|counter| {
                let mut input_with_counter = [0u8; 48];
                input_with_counter[..32].copy_from_slice(&hash);
                input_with_counter[32..].copy_from_slice(&counter.to_le_bytes());
                let dg = blake2::Blake2b512::digest(input_with_counter);
                // let dg = <[u8; 32]>::try_from(&dg.as_slice()[..32]).unwrap();
                Scalar::from_okm(dg.as_slice()[..48].into())
            })
            .collect()
    }

    pub fn update_chip_data(alpha: &Scalar, bytes: &[u8; 76]) {
        let msm_num = 25;
        let ntt_num = 26;
        let points_sub = Self::fast_generate_point(&alpha, 8);
        let mut point_g1 = vec![];
        for _ in 0..1 << (msm_num - 8) {
            point_g1.extend_from_slice(&points_sub);
        }
        let scalars = Self::hash_to_coefficients(bytes, 1 << ntt_num);
        Self::pipezk_fast_coin_transform_points2chips_rust(&scalars, &point_g1).unwrap();
    }

    pub fn compute_point(chip_id: u8, nonce: &[Scalar]) -> G1Affine {
        let s0 = Scalar([0x1, 0, 0, 0]);
        let mut msm_ret: Vec<G1Projective> = vec![G1Projective::identity(); 10];
        Self::pipezk_fast_coin_flow_rust(chip_id, &nonce, &mut msm_ret).unwrap();

        let mut soc_ret_g1: G1Projective = G1Affine::identity().into();
        soc_ret_g1 = msm_ret.iter().fold(soc_ret_g1, |s, a| s + *a).mul(s0);
        G1Affine::from(soc_ret_g1)
    }

    pub fn string_to_bls_scalar(input: &str) -> Scalar {
        let hash = Sha256::digest(input.as_bytes());
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&hash);
        Scalar::from_bytes(&bytes).unwrap_or_else(Scalar::zero)
    }

    pub fn string_to_bytes_76(s: &str) -> [u8; 76] {
        let mut bytes = [0u8; 76];
        let s_bytes = s.as_bytes();
        let len = s_bytes.len().min(76);
        bytes[..len].copy_from_slice(&s_bytes[..len]);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use console::{
        account::{Address, PrivateKey},
        network::Network,
        prelude::{FromBytes, TestRng, ToBits as TBits, ToBytes, Uniform},
        types::Field,
    };

    use anyhow::Result;
    use core::marker::PhantomData;
    use rand::{CryptoRng, Rng, RngCore, SeedableRng};
    use rand_chacha::ChaChaRng;

    type CurrentNetwork = console::network::MainnetV0;

    const ITERATIONS: u64 = 100;

    pub struct SimplePuzzle<N: Network>(PhantomData<N>);

    impl<N: Network> PuzzleTrait<N> for SimplePuzzle<N> {
        /// Initializes a new instance of the puzzle.
        fn new() -> Self {
            Self(PhantomData)
        }

        /// Returns the leaves for the puzzle, given the epoch hash and seeded RNG.
        fn to_leaves(&self, epoch_hash: N::BlockHash, rng: &mut ChaChaRng) -> Result<Vec<Vec<bool>>> {
            // Sample a random number of leaves.
            let num_leaves = self.num_leaves(epoch_hash)?;
            // Sample random field elements for each of the leaves, and convert them to bits.
            let leaves = (0..num_leaves).map(|_| Field::<N>::rand(rng).to_bits_le()).collect::<Vec<_>>();
            // Return the leaves.
            Ok(leaves)
        }

        /// Returns the batches of leaves for the puzzle, given the epoch hash and seeded RNGs.
        fn to_all_leaves(&self, epoch_hash: N::BlockHash, rngs: Vec<ChaChaRng>) -> Result<Vec<Vec<Vec<bool>>>> {
            // Sample a random number of leaves.
            let num_leaves = self.num_leaves(epoch_hash)?;
            // Initialize the list of leaves.
            let mut leaves = Vec::with_capacity(rngs.len());
            // Construct the epoch inputs.
            for mut rng in rngs {
                // Sample random field elements for each of the leaves, and convert them to bits.
                leaves.push((0..num_leaves).map(|_| Field::<N>::rand(&mut rng).to_bits_le()).collect::<Vec<_>>());
            }
            // Return the leaves.
            Ok(leaves)
        }
    }

    impl<N: Network> SimplePuzzle<N> {
        /// Returns the number of leaves given the epoch hash.
        pub fn num_leaves(&self, epoch_hash: N::BlockHash) -> Result<usize> {
            const MIN_NUMBER_OF_LEAVES: usize = 100;
            const MAX_NUMBER_OF_LEAVES: usize = 200;

            // Prepare the seed.
            let seed = u64::from_bytes_le(&epoch_hash.to_bytes_le()?[0..8])?;
            // Seed a random number generator from the epoch hash.
            let mut epoch_rng = ChaChaRng::seed_from_u64(seed);
            // Sample a random number of leaves.
            Ok(epoch_rng.gen_range(MIN_NUMBER_OF_LEAVES..MAX_NUMBER_OF_LEAVES))
        }
    }

    /// Samples a new puzzle.
    fn sample_puzzle() -> Puzzle<CurrentNetwork> {
        Puzzle::<CurrentNetwork>::new::<SimplePuzzle<CurrentNetwork>>()
    }

    #[test]
    fn test_puzzle() {
        let mut rng = TestRng::default();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for batch_size in 1..=CurrentNetwork::MAX_SOLUTIONS {
            // Initialize the solutions.
            let solutions = (0..batch_size)
                .map(|_| puzzle.prove(epoch_hash, rng.gen(), rng.gen(), None).unwrap())
                .collect::<Vec<_>>();
            let solutions = PuzzleSolutions::new(solutions).unwrap();

            // Ensure the solutions are valid.
            assert!(puzzle.check_solutions(&solutions, epoch_hash, 0u64).is_ok());

            // Ensure the solutions are invalid.
            let bad_epoch_hash = rng.gen();
            assert!(puzzle.check_solutions(&solutions, bad_epoch_hash, 0u64).is_err());
        }
    }

    #[test]
    fn test_prove_with_minimum_proof_target() {
        let mut rng = TestRng::default();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for _ in 0..ITERATIONS {
            let private_key = PrivateKey::<CurrentNetwork>::new(&mut rng).unwrap();
            let address = Address::try_from(private_key).unwrap();
            let counter = u64::rand(&mut rng);

            let solution = puzzle.prove(epoch_hash, address, counter, None).unwrap();
            let proof_target = puzzle.get_proof_target(&solution).unwrap();

            // Assert that the operation will pass if the minimum target is low enough.
            assert!(puzzle.prove(epoch_hash, address, counter, Some(proof_target)).is_ok());

            // Assert that the operation will fail if the minimum target is too high.
            assert!(puzzle.prove(epoch_hash, address, counter, Some(proof_target.saturating_add(1))).is_err());

            let solutions = PuzzleSolutions::new(vec![solution]).unwrap();

            // Ensure the solution is valid.
            assert!(puzzle.check_solutions(&solutions, epoch_hash, proof_target).is_ok());

            // Ensure the solution is invalid.
            assert!(puzzle.check_solutions(&solutions, epoch_hash, proof_target.saturating_add(1)).is_err());
        }
    }

    #[test]
    fn test_prove_with_no_minimum_proof_target() {
        let mut rng = rand::thread_rng();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        // Generate inputs.
        let private_key = PrivateKey::<CurrentNetwork>::new(&mut rng).unwrap();
        let address = Address::try_from(private_key).unwrap();

        // Generate a solution.
        let solution = puzzle.prove(epoch_hash, address, rng.gen(), None).unwrap();
        assert!(puzzle.check_solution(&solution, epoch_hash, 0u64).is_ok());

        let solutions = PuzzleSolutions::new(vec![solution]).unwrap();
        assert!(puzzle.check_solutions(&solutions, epoch_hash, 0u64).is_ok());
    }

    #[test]
    fn test_check_solution_with_incorrect_target_fails() {
        let mut rng = rand::thread_rng();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        // Generate inputs.
        let private_key = PrivateKey::<CurrentNetwork>::new(&mut rng).unwrap();
        let address = Address::try_from(private_key).unwrap();

        // Generate a solution.
        let solution = puzzle.prove(epoch_hash, address, rng.gen(), None).unwrap();

        // Generate a solution with an incorrect target.
        let incorrect_solution = Solution::new(*solution.partial_solution(), solution.target().saturating_add(1));

        // Ensure the incorrect solution is invalid.
        assert!(puzzle.check_solution(&incorrect_solution, epoch_hash, 0u64).is_err());

        // Ensure the invalid solution is invalid on a fresh puzzle instance.
        let new_puzzle = sample_puzzle();
        assert!(new_puzzle.check_solution(&incorrect_solution, epoch_hash, 0u64).is_err());

        // Ensure the incorrect solutions are invalid.
        let incorrect_solutions = PuzzleSolutions::new(vec![incorrect_solution]).unwrap();
        assert!(puzzle.check_solutions(&incorrect_solutions, epoch_hash, 0u64).is_err());

        // Ensure the incorrect solutions are invalid on a fresh puzzle instance.
        let new_puzzle = sample_puzzle();
        assert!(new_puzzle.check_solutions(&incorrect_solutions, epoch_hash, 0u64).is_err());
    }

    #[test]
    fn test_check_solutions_with_incorrect_target_fails() {
        let mut rng = TestRng::default();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for batch_size in 1..=CurrentNetwork::MAX_SOLUTIONS {
            // Initialize the incorrect solutions.
            let incorrect_solutions = (0..batch_size)
                .map(|_| {
                    let solution = puzzle.prove(epoch_hash, rng.gen(), rng.gen(), None).unwrap();
                    Solution::new(*solution.partial_solution(), solution.target().saturating_add(1))
                })
                .collect::<Vec<_>>();
            let incorrect_solutions = PuzzleSolutions::new(incorrect_solutions).unwrap();

            // Ensure the incorrect solutions are invalid.
            assert!(puzzle.check_solutions(&incorrect_solutions, epoch_hash, 0u64).is_err());

            // Ensure the incorrect solutions are invalid on a fresh puzzle instance.
            let new_puzzle = sample_puzzle();
            assert!(new_puzzle.check_solutions(&incorrect_solutions, epoch_hash, 0u64).is_err());
        }
    }

    #[test]
    fn test_check_solutions_with_duplicate_nonces() {
        let mut rng = TestRng::default();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();
        // Initialize an address.
        let address = rng.gen();
        // Initialize a counter.
        let counter = rng.gen();

        for batch_size in 1..=CurrentNetwork::MAX_SOLUTIONS {
            // Initialize the solutions.
            let solutions =
                (0..batch_size).map(|_| puzzle.prove(epoch_hash, address, counter, None).unwrap()).collect::<Vec<_>>();
            // Ensure the solutions are invalid, if the batch size is greater than 1.
            let solutions = match batch_size {
                1 => PuzzleSolutions::new(solutions).unwrap(),
                _ => {
                    assert!(PuzzleSolutions::new(solutions).is_err());
                    continue;
                }
            };
            match batch_size {
                1 => assert!(puzzle.check_solutions(&solutions, epoch_hash, 0u64).is_ok()),
                _ => unreachable!("There are duplicates that should not reach this point in the test"),
            }
        }
    }

    #[test]
    fn test_get_proof_targets_without_cache() {
        let mut rng = TestRng::default();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for batch_size in 1..=CurrentNetwork::MAX_SOLUTIONS {
            // Initialize a new puzzle.
            let puzzle = sample_puzzle();
            // Initialize the solutions.
            let solutions = (0..batch_size)
                .map(|_| puzzle.prove(epoch_hash, rng.gen(), rng.gen(), None).unwrap())
                .collect::<Vec<_>>();
            let solutions = PuzzleSolutions::new(solutions).unwrap();

            // Reinitialize the puzzle to *clear the cache*.
            let puzzle = sample_puzzle();

            // Compute the proof targets.
            let proof_targets = puzzle.get_proof_targets(&solutions).unwrap();

            // Ensure the proof targets are correct.
            for ((_, solution), proof_target) in solutions.iter().zip(proof_targets) {
                assert_eq!(puzzle.get_proof_target(solution).unwrap(), proof_target);
            }
        }
    }

    #[test]
    fn test_get_proof_targets_with_partial_cache() {
        let mut rng = TestRng::default();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for batch_size in 1..=CurrentNetwork::MAX_SOLUTIONS {
            // Initialize a new puzzle.
            let puzzle = sample_puzzle();
            // Initialize the solutions.
            let solutions = (0..batch_size)
                .map(|_| puzzle.prove(epoch_hash, rng.gen(), rng.gen(), None).unwrap())
                .collect::<Vec<_>>();
            let solutions = PuzzleSolutions::new(solutions).unwrap();

            // Reinitialize the puzzle to *clear the cache*.
            let puzzle = sample_puzzle();

            // Partially fill the cache.
            for solution in solutions.values() {
                // Flip a coin.
                if rng.gen::<bool>() {
                    // This operation will fill the cache.
                    puzzle.get_proof_target(solution).unwrap();
                }
            }

            // Compute the proof targets.
            let proof_targets = puzzle.get_proof_targets(&solutions).unwrap();

            // Ensure the proof targets are correct.
            for ((_, solution), proof_target) in solutions.iter().zip(proof_targets) {
                assert_eq!(puzzle.get_proof_target(solution).unwrap(), proof_target);
            }
        }
    }

    /// Use `cargo test profiler --features timer` to run this test.
    #[ignore]
    #[test]
    fn test_profiler() -> Result<()> {
        fn sample_address_and_counter(rng: &mut (impl CryptoRng + RngCore)) -> (Address<CurrentNetwork>, u64) {
            let private_key = PrivateKey::new(rng).unwrap();
            let address = Address::try_from(private_key).unwrap();
            let counter = rng.next_u64();
            (address, counter)
        }

        let mut rng = rand::thread_rng();

        // Initialize a new puzzle.
        let puzzle = sample_puzzle();

        // Initialize an epoch hash.
        let epoch_hash = rng.gen();

        for batch_size in [1, 2, <CurrentNetwork as Network>::MAX_SOLUTIONS] {
            // Generate the solutions.
            let solutions = (0..batch_size)
                .map(|_| {
                    let (address, counter) = sample_address_and_counter(&mut rng);
                    puzzle.prove(epoch_hash, address, counter, None).unwrap()
                })
                .collect::<Vec<_>>();
            // Construct the solutions.
            let solutions = PuzzleSolutions::new(solutions).unwrap();
            // Verify the solutions.
            puzzle.check_solutions(&solutions, epoch_hash, 0u64).unwrap();
        }

        bail!("\n\nRemember to #[ignore] this test!\n\n")
    }
}
