#ifndef PIPEZK_ALGORITHM_H
#define PIPEZK_ALGORITHM_H

#include <stdint.h>
#include <unistd.h>
enum class Operate;
#ifdef __cplusplus
extern "C"
{
#endif
    /// @brief Acceleration operators that support modular operations. The basic operations supported here are: addition, subtraction,
    ///        multiplication, multiplication and addition, multiplication and subtraction, multiplication and multiplication of modular operations;
    /// @param op Used to distinguish operation types. The basic operations are: addition, subtraction, multiplication,
    ///             multiplication and addition, multiplication and subtraction, multiplication and multiplication of modular operations.
    /// @param coeffs_a input a
    /// @param coeffs_b input b
    /// @param coeffs_c input c
    /// @param coeffs_out output,
    /// @param log_domain_size the size of input must more than 2^log_domain_size, Otherwise, a memory error occurs
    /// @return 0:successful, other failed
    int pipezk_mul_mod(Operate op, void *coeffs_a, void *coeffs_b, void *coeffs_c, void *coeffs_out, uint32_t log_domain_size);

    /// @brief Compute a FFT.
    /// @param coeffs input and output data
    /// @param log_domain_size the size of input must more than 2^log_domain_size, Otherwise, a memory error occurs
    /// @return 0:successful, other failed
    int pipezk_fft(void *coeffs, uint32_t log_domain_size);

    /// @brief Compute a iFFT.
    /// @param coeffs input and output data
    /// @param log_domain_size the size of input must more than 2^log_domain_size, Otherwise, a memory error occurs
    /// @return 0:successful, other failed
    int pipezk_ifft(void *coeffs, uint32_t log_domain_size);

    /// @brief Compute a coset FFT.
    /// @param coeffs input and output data
    /// @param log_domain_size the size of input must more than 2^log_domain_size, Otherwise, a memory error occurs
    /// @return 0:successful, other failed
    int pipezk_coset_fft(void *coeffs, uint32_t log_domain_size);

    /// @brief Multi-Scalar Multiplication (MSM)
    /// @param scalars Let scalars∈ F be elements of the corresponding scalar field.
    /// @param points Let points∈ G be elements of a group (with prime order), when P_update is false,this can be a nullptr
    /// @param point_out output, result of MSM
    /// @param point_out_size the size of point_out,
    /// @param log_domain_size the size of input must more than 2^log_domain_size, Otherwise, a memory error occurs
    /// @param P_update Whether to update point data, true：update, false：not need send points to chips
    /// @return
    int pipezk_msm(void *const scalars, void *const points, void *point_out, uint32_t point_out_size, uint32_t log_domain_size, bool P_update);

    /// @brief It is used to store points data on ddr in advance, to save the transmission cost of points data during operation, and to use the acceleration strategy of msm segmented calculation.
    /// @param base projective coordinate system (the point of the three coordinates), not the affine coordinate system
    /// @param log_domain_size the size of points must more than 2^log_domain_size, Otherwise, a memory error occurs
    void transform_points2multichips(void *const base, uint32_t log_domain_size);

    void pipezk_fast_coin_transform_points2chips(void *const coeffs, void *const base);
    int pipezk_fast_coin_flow(uint8_t chip_id, void *nonce, uint64_t nonce_len, void *msm_ret);
#ifdef __cplusplus
}
#endif
#endif
