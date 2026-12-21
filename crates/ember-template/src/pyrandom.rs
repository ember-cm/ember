use sha2::{Digest, Sha512};

const N: usize = 624;
const M: usize = 397;

pub(crate) struct PyRandom {
    state: Vec<u32>,
    index: usize,
}

impl PyRandom {
    pub(crate) fn from_str_seed(seed: &str) -> Self {
        let mut bytes = seed.as_bytes().to_vec();
        bytes.extend_from_slice(&Sha512::digest(seed.as_bytes()));
        Self::from_big_endian(&bytes)
    }

    pub(crate) fn from_int_seed(seed: i64) -> Self {
        Self::from_big_endian(&seed.unsigned_abs().to_be_bytes())
    }

    fn from_big_endian(bytes: &[u8]) -> Self {
        let mut words: Vec<u32> = Vec::new();
        for chunk in bytes.rchunks(4) {
            let mut word = [0u8; 4];
            let offset = 4usize.saturating_sub(chunk.len());
            for (slot, byte) in word.iter_mut().skip(offset).zip(chunk) {
                *slot = *byte;
            }
            words.push(u32::from_be_bytes(word));
        }
        while words.len() > 1 && words.last() == Some(&0) {
            words.pop();
        }
        if words.is_empty() {
            words.push(0);
        }
        let mut random = Self {
            state: vec![0; N],
            index: N,
        };
        random.init_by_array(&words);
        random
    }

    fn at(&self, index: usize) -> u32 {
        self.state.get(index % N).copied().unwrap_or_default()
    }

    fn set(&mut self, index: usize, value: u32) {
        if let Some(slot) = self.state.get_mut(index % N) {
            *slot = value;
        }
    }

    fn init_genrand(&mut self, seed: u32) {
        self.set(0, seed);
        let mut previous = seed;
        for index in 1..N {
            let i = u32::try_from(index).unwrap_or_default();
            previous = 1_812_433_253u32
                .wrapping_mul(previous ^ (previous >> 30))
                .wrapping_add(i);
            self.set(index, previous);
        }
        self.index = N;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19_650_218);
        let mut i = 1usize;
        let mut j = 0usize;
        for _ in 0..N.max(key.len()) {
            let previous = self.at(i - 1);
            let mixed = (previous ^ (previous >> 30)).wrapping_mul(1_664_525);
            let k = key.get(j).copied().unwrap_or_default();
            let jj = u32::try_from(j).unwrap_or_default();
            let value = (self.at(i) ^ mixed).wrapping_add(k).wrapping_add(jj);
            self.set(i, value);
            i += 1;
            j += 1;
            if i >= N {
                self.set(0, self.at(N - 1));
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            let previous = self.at(i - 1);
            let mixed = (previous ^ (previous >> 30)).wrapping_mul(1_566_083_941);
            let ii = u32::try_from(i).unwrap_or_default();
            let value = (self.at(i) ^ mixed).wrapping_sub(ii);
            self.set(i, value);
            i += 1;
            if i >= N {
                self.set(0, self.at(N - 1));
                i = 1;
            }
        }
        self.set(0, 0x8000_0000);
        self.index = N;
    }

    fn generate(&mut self) {
        for k in 0..N {
            let y = (self.at(k) & 0x8000_0000) | (self.at(k + 1) & 0x7fff_ffff);
            let mut value = self.at(k + M) ^ (y >> 1);
            if y & 1 != 0 {
                value ^= 0x9908_b0df;
            }
            self.set(k, value);
        }
        self.index = 0;
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= N {
            self.generate();
        }
        let mut y = self.at(self.index);
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    fn bits(&mut self, count: u32) -> u64 {
        if count <= 32 {
            return u64::from(self.next_u32() >> (32 - count));
        }
        let mut result = 0u64;
        let mut shift = 0u32;
        let mut left = count;
        while left > 0 {
            let take = left.min(32);
            let word = u64::from(self.next_u32() >> (32 - take));
            result |= word << shift;
            shift += 32;
            left -= take;
        }
        result
    }

    pub(crate) fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        let k = u64::BITS - n.leading_zeros();
        loop {
            let r = self.bits(k);
            if r < n {
                return r;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PyRandom;

    #[test]
    fn matches_python_for_string_and_int_seeds() {
        assert_eq!(
            PyRandom::from_str_seed("web1.example.com").below(65534),
            32220
        );
        assert_eq!(PyRandom::from_int_seed(42).below(100), 81);
        assert_eq!(PyRandom::from_str_seed("x").below(4), 2);
        assert_eq!(5 + 3 * PyRandom::from_int_seed(7).below(32), 65);
    }
}
